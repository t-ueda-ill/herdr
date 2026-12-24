//! `verify.*`: runs the checks a repository names in `.herdr/verify.toml`
//! where its agent works. The app thread keeps the runs; workers read the
//! file, take the snapshots and run the commands.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Instant;

use crate::api::schema::{
    Location, Method, Request, ResponseResult, VerifyAllowParams, VerifyState, VerifyTarget,
};
use crate::app::App;
use crate::changes::{self, Failure, ListQuery, Store};
use crate::container::ContainerShell;
use crate::offhost::exec::Programs;
use crate::offhost::PaneEnvironment;
use crate::tasks::TaskId;
use crate::verify::exec::{run_check, Outcome, Site};
use crate::verify::{
    busy, Asked, Begun, Check, CheckResult, Definition, Ending, Place, VerifyId, VerifyTable,
};

use super::changes::WorkTree;
use super::responses::{encode_error, encode_success};

/// Files named when the work tree changed during a run.
const CHANGED_NAMED: usize = 5;
const CANCELLED: &str = "cancelled";

type Found = Result<(Place, Definition), Failure>;

/// Where a run's commands go.
#[derive(Debug, Clone)]
pub(crate) struct VerifySite {
    work_tree: WorkTree,
    location: Location,
    shell: String,
}

/// What a worker tells the app.
#[derive(Debug)]
pub(crate) enum VerifyEvent {
    /// The file of a new request was read.
    Found {
        request: String,
        respond_to: Sender<String>,
        /// The user asked in Herdr, which shows the commands itself.
        by_user: bool,
        asked: Asked,
        site: Box<VerifySite>,
        found: Found,
    },
    /// The file was read again after the user allowed it.
    FoundAgain {
        id: VerifyId,
        found: Found,
    },
    CheckEnded {
        id: VerifyId,
        result: CheckResult,
    },
    Ended {
        id: VerifyId,
        ending: Ending,
    },
}

/// News of a run for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifyNotice {
    pub(crate) title: &'static str,
    pub(crate) body: String,
    pub(crate) pane_id: Option<String>,
    /// The user has to do something.
    pub(crate) asks: bool,
}

/// An unfinished run's place and the flag that cancels it.
#[derive(Debug)]
struct Active {
    site: VerifySite,
    stop: Arc<AtomicBool>,
}

#[derive(Debug)]
pub(crate) struct VerifyRuns {
    pub(crate) table: VerifyTable,
    active: HashMap<VerifyId, Active>,
    /// What the server has not told the user yet.
    pub(crate) notices: Vec<VerifyNotice>,
    store: crate::persist::verify::VerifyStore,
}

impl VerifyRuns {
    pub(crate) fn load(persist: bool) -> Self {
        let (table, store) = crate::persist::verify::VerifyStore::open(persist);
        Self {
            table: table.restarted(crate::tasks::unix_ms()),
            active: HashMap::new(),
            notices: Vec::new(),
            store,
        }
    }

    /// Saves the last state and stops later saves: the server exits, or its
    /// replacement owns the file from now on.
    pub(crate) fn close(&mut self) {
        self.store.save(&self.table);
        self.store.close();
    }

    /// The handoff rolled back: this server owns the file again.
    #[cfg(unix)]
    pub(crate) fn reopen(&mut self) {
        self.store.reopen();
        self.store.save(&self.table);
    }
}

/// Refuses `verify.allow` from the public socket. Why: an agent reaches that
/// socket through the CLI and would allow its own commands. The user's clients
/// come through the client endpoint.
pub(crate) fn public_denial(request: &Request) -> Option<String> {
    matches!(request.method, Method::VerifyAllow(_)).then(|| {
        encode_error(
            request.id.clone(),
            "verify_allow_in_tui",
            "only the user can allow checks, in Herdr itself: choose Run checks in the pane's right-click menu",
        )
    })
}

fn find(site: &VerifySite) -> Found {
    let deadline = Instant::now() + site.work_tree.budget();
    site.work_tree.on_host_or(
        deadline,
        || crate::verify::place::on_host(&site.work_tree.dir, site.location.clone(), deadline),
        |runner| crate::verify::place::off_host(runner, &site.work_tree.dir, site.location.clone()),
    )
}

impl App {
    /// Starts `verify.run`. Returns false for any other method. Why the answer
    /// waits for the file: a place without checks is an error, not a run.
    pub(crate) fn handle_deferred_verify_api_request(
        &mut self,
        request: Request,
        respond_to: Sender<String>,
        by_user: bool,
    ) -> bool {
        let Request { id, method } = request;
        let Method::VerifyRun(params) = method else {
            return false;
        };
        let (asked, site) = match self.verify_site(params.task_id, params.pane_id) {
            Ok(found) => found,
            Err((code, message)) => {
                let _ = respond_to.send(encode_error(id, code, message));
                return true;
            }
        };
        let Some(permit) = self.try_acquire_directory_slot(&id, &respond_to) else {
            return true;
        };
        let event_tx = self.event_tx.clone();
        let job = (id, respond_to, asked, site, permit);
        let spawned = crate::thread_spawn::spawn_named_with(
            "herdr-verify-find",
            job,
            move |(request, respond_to, asked, site, _permit)| {
                let found = find(&site);
                let _ = event_tx.blocking_send(crate::events::AppEvent::Verify(Box::new(
                    VerifyEvent::Found {
                        request,
                        respond_to,
                        by_user,
                        asked,
                        site: Box::new(site),
                        found,
                    },
                )));
            },
        );
        if let Err(((id, respond_to, ..), err)) = spawned {
            tracing::warn!(err = %err, "failed to spawn verify thread");
            let _ = respond_to.send(encode_error(
                id,
                "verify_failed",
                format!("could not start: {err}"),
            ));
        }
        true
    }

    fn verify_site(
        &mut self,
        task_id: Option<String>,
        pane_id: Option<String>,
    ) -> Result<(Asked, VerifySite), Failure> {
        let (subject, terminal) = match (&task_id, &pane_id) {
            (Some(task), None) => {
                let subject = self.task_changes(task)?;
                let terminal = TaskId::parse(task)
                    .and_then(|id| self.state.tasks.get(id))
                    .map(|task| task.terminal.clone());
                (subject, terminal)
            }
            (None, Some(pane)) => {
                let subject = self.pane_changes(pane)?;
                let terminal = self
                    .parse_pane_id(pane)
                    .and_then(|(ws_idx, pane)| self.state.terminal_id_for_pane(ws_idx, pane));
                (subject, terminal)
            }
            _ => {
                return Err((
                    "invalid_params",
                    "name either task_id or pane_id".to_owned(),
                ))
            }
        };
        // Why refused even from the user's own TUI: herdr keeps what a check
        // writes, and nothing of a protected host is kept.
        let protected = match &subject.work_tree.environment {
            None => false,
            Some(environment) => {
                let ssh = match &**environment {
                    PaneEnvironment::Ssh(ssh) => Some(ssh),
                    PaneEnvironment::Container(container) => container.ssh.as_ref(),
                };
                ssh.is_some_and(|ssh| ssh.protected)
            }
        };
        if protected {
            return Err((
                super::protected_hosts::ERROR_CODE,
                "herdr runs nothing and keeps nothing on a protected host".to_owned(),
            ));
        }
        if subject.work_tree.environment.is_none() && !cfg!(unix) {
            return Err((
                "platform_unsupported",
                "checks cannot run on a Windows host".to_owned(),
            ));
        }
        let shell = match subject.work_tree.environment.as_deref() {
            None => self.state.default_shell.trim().to_owned(),
            Some(PaneEnvironment::Container(container)) => match &container.shell {
                ContainerShell::Explicit(shell) => shell.clone(),
                ContainerShell::BashOrSh => String::new(),
            },
            Some(PaneEnvironment::Ssh(_)) => String::new(),
        };
        Ok((
            Asked {
                task: task_id
                    .as_deref()
                    .and_then(TaskId::parse)
                    .map(TaskId::public),
                terminal,
                shared_with: subject.shared_with,
            },
            VerifySite {
                work_tree: subject.work_tree,
                location: subject.location,
                shell,
            },
        ))
    }

    pub(super) fn handle_verify_event(&mut self, event: VerifyEvent) {
        match event {
            VerifyEvent::Found {
                request,
                respond_to,
                by_user,
                asked,
                site,
                found,
            } => {
                let response = self.begin_verify(request, by_user, asked, *site, found);
                let _ = respond_to.send(response);
            }
            VerifyEvent::FoundAgain { id, found } => self.resume_verify(id, found),
            VerifyEvent::CheckEnded { id, result } => self.verify.table.add_result(id, result),
            VerifyEvent::Ended { id, ending } => self.end_verify(id, ending),
        }
    }

    fn begin_verify(
        &mut self,
        request: String,
        by_user: bool,
        asked: Asked,
        site: VerifySite,
        found: Found,
    ) -> String {
        let (place, definition) = match found {
            Ok(found) => found,
            Err((code, message)) => return encode_error(request, code, message),
        };
        let now = crate::tasks::unix_ms();
        let id = match self.verify.table.begin(asked, place, definition, now) {
            Begun::Existing(id) => id,
            Begun::Busy => {
                let (code, message) = busy();
                return encode_error(request, code, message);
            }
            Begun::Waiting(id) => {
                self.track_verify(id, site);
                if !by_user {
                    self.note_verify(id);
                }
                id
            }
            Begun::Run(id) => {
                self.track_verify(id, site);
                self.start_verify(id);
                id
            }
        };
        self.save_verify();
        self.verify_response(request, id)
    }

    fn track_verify(&mut self, id: VerifyId, site: VerifySite) {
        self.verify.active.insert(
            id,
            Active {
                site,
                stop: Arc::new(AtomicBool::new(false)),
            },
        );
    }

    fn end_verify(&mut self, id: VerifyId, ending: Ending) {
        self.verify.active.remove(&id);
        self.verify
            .table
            .finish(id, ending, crate::tasks::unix_ms());
        self.note_verify(id);
        self.save_verify();
    }

    /// Keeps news of the run for the server to tell the user.
    fn note_verify(&mut self, id: VerifyId) {
        let Some(run) = self.verify.table.get(id) else {
            return;
        };
        let names = || {
            let names: Vec<&str> = run
                .definition
                .checks
                .iter()
                .map(|check| check.name.as_str())
                .collect();
            names.join(", ")
        };
        let (title, news) = match run.state {
            VerifyState::Waiting => (
                "checks wait for you",
                format!("{}: right-click the pane, Run checks", names()),
            ),
            VerifyState::Passed => ("checks passed", names()),
            VerifyState::Failed => {
                let news = run
                    .results
                    .last()
                    .zip(
                        run.definition
                            .checks
                            .get(run.results.len().saturating_sub(1)),
                    )
                    .map(|(result, check)| match result.exit_code {
                        Some(code) => format!("{} exited with {code}", check.name),
                        None => format!("{} took too long", check.name),
                    });
                ("checks failed", news.unwrap_or_default())
            }
            VerifyState::Changed => ("checks passed, but files changed", names()),
            VerifyState::Stopped if run.reason.as_deref() != Some(CANCELLED) => {
                ("checks stopped", run.reason.clone().unwrap_or_default())
            }
            _ => return,
        };
        let folder = run.place.top.rsplit('/').next().unwrap_or_default();
        let notice = VerifyNotice {
            title,
            body: format!("{folder} · {news}"),
            pane_id: self.verify_pane(&run.asked),
            asks: run.state == VerifyState::Waiting,
        };
        self.verify.notices.push(notice);
    }

    fn save_verify(&mut self) {
        self.verify.store.save(&self.verify.table);
    }

    /// Runs the commands of a run the user allowed.
    fn start_verify(&mut self, id: VerifyId) {
        let (Some(run), Some(active)) = (self.verify.table.get(id), self.verify.active.get(&id))
        else {
            return;
        };
        let checks = run.definition.checks.clone();
        let mut site = active.site.clone();
        // Why the top: the agent's own directory can be any folder below it.
        site.work_tree.dir = run.place.top.clone();
        let stop = active.stop.clone();
        let event_tx = self.event_tx.clone();
        let spawned = crate::thread_spawn::spawn_named("herdr-verify", move || {
            let tell = |event| {
                let _ = event_tx.blocking_send(crate::events::AppEvent::Verify(Box::new(event)));
            };
            let ending = run_checks(&site, &checks, &stop, |result| {
                tell(VerifyEvent::CheckEnded { id, result });
            });
            tell(VerifyEvent::Ended { id, ending });
        });
        if let Err(err) = spawned {
            tracing::warn!(err = %err, "failed to spawn verify thread");
            self.end_verify(id, Ending::stopped(format!("could not start: {err}")));
        }
    }

    pub(super) fn handle_verify_allow(&mut self, id: String, params: VerifyAllowParams) -> String {
        let Some(run) = VerifyId::parse(&params.verify_id) else {
            return not_found(id, &params.verify_id);
        };
        if let Err((code, message)) = self.verify.table.allow(run, &params.definition) {
            return encode_error(id, code, message);
        }
        // Why read again: the file may have changed since it was shown.
        if let Some(active) = self.verify.active.get(&run) {
            let site = active.site.clone();
            let event_tx = self.event_tx.clone();
            let spawned = crate::thread_spawn::spawn_named("herdr-verify-find", move || {
                let found = find(&site);
                let _ = event_tx.blocking_send(crate::events::AppEvent::Verify(Box::new(
                    VerifyEvent::FoundAgain { id: run, found },
                )));
            });
            if let Err(err) = spawned {
                self.end_verify(run, Ending::stopped(format!("could not start: {err}")));
            }
        }
        self.save_verify();
        self.verify_response(id, run)
    }

    fn resume_verify(&mut self, id: VerifyId, found: Found) {
        let cancelled = self
            .verify
            .active
            .get(&id)
            .is_none_or(|active| active.stop.load(Ordering::Relaxed));
        if cancelled {
            return self.end_verify(id, Ending::stopped(CANCELLED));
        }
        match found {
            Err((_, message)) => self.end_verify(id, Ending::stopped(message)),
            Ok((place, definition)) => {
                if self.verify.table.confirm(id, place, definition) {
                    self.start_verify(id);
                } else {
                    self.note_verify(id);
                }
                self.save_verify();
            }
        }
    }

    pub(super) fn handle_verify_cancel(&mut self, id: String, target: VerifyTarget) -> String {
        let Some((run, state)) = VerifyId::parse(&target.verify_id)
            .and_then(|run| Some((run, self.verify.table.get(run)?.state)))
        else {
            return not_found(id, &target.verify_id);
        };
        match state {
            VerifyState::Waiting => self.end_verify(run, Ending::stopped(CANCELLED)),
            VerifyState::Running => {
                if let Some(active) = self.verify.active.get(&run) {
                    active.stop.store(true, Ordering::Relaxed);
                }
            }
            _ => {}
        }
        self.verify_response(id, run)
    }

    pub(super) fn handle_verify_get(&mut self, id: String, target: VerifyTarget) -> String {
        match VerifyId::parse(&target.verify_id) {
            Some(run) => self.verify_response(id, run),
            None => not_found(id, &target.verify_id),
        }
    }

    pub(super) fn handle_verify_list(&mut self, id: String) -> String {
        let verify = self
            .verify
            .table
            .iter()
            .map(|run| {
                self.verify
                    .table
                    .info(run, self.verify_pane(&run.asked), false)
            })
            .collect();
        encode_success(id, ResponseResult::VerifyList { verify })
    }

    fn verify_pane(&self, asked: &Asked) -> Option<String> {
        self.terminal_public_pane_id(asked.terminal.as_ref()?)
    }

    fn verify_response(&self, id: String, run: VerifyId) -> String {
        match self.verify.table.get(run) {
            Some(run) => {
                let pane = self.verify_pane(&run.asked);
                let verify = self.verify.table.info(run, pane, true);
                encode_success(id, ResponseResult::Verify { verify })
            }
            None => not_found(id, &run.public()),
        }
    }
}

fn not_found(id: String, verify_id: &str) -> String {
    encode_error(id, "verify_not_found", format!("no run {verify_id}"))
}

/// Runs the checks in order until one fails, between two snapshots of the
/// work tree.
fn run_checks(
    site: &VerifySite,
    checks: &[Check],
    stop: &AtomicBool,
    mut ended: impl FnMut(CheckResult),
) -> Ending {
    let store = Store::view(crate::tasks::unix_ms());
    let before = match snapshot(site, &store) {
        Ok(tree) => tree,
        Err((_, message)) => return Ending::stopped(message),
    };
    for check in checks {
        let outcome = run_check(
            &Programs::system(),
            &Site {
                environment: site.work_tree.environment.as_deref(),
                dir: &site.work_tree.dir,
                shell: &site.shell,
            },
            &check.run,
            check.timeout(),
            stop,
        );
        match outcome {
            Err(reason) => return Ending::stopped(reason),
            Ok(Outcome::Cancelled) => return Ending::stopped(CANCELLED),
            Ok(Outcome::Ended(result)) => {
                let passed = result.passed();
                ended(result);
                if !passed {
                    return Ending {
                        state: VerifyState::Failed,
                        tree: Some(before),
                        reason: None,
                    };
                }
            }
        }
    }
    match changed_since(site, &store, &before) {
        Err((_, message)) => Ending::stopped(format!(
            "every check passed, but herdr could not tell whether files changed: {message}"
        )),
        Ok(None) => Ending {
            state: VerifyState::Passed,
            tree: Some(before),
            reason: None,
        },
        Ok(Some(files)) => Ending {
            state: VerifyState::Changed,
            tree: Some(before),
            reason: Some(format!("files changed while the checks ran: {files}")),
        },
    }
}

fn snapshot(site: &VerifySite, store: &Store) -> Result<String, Failure> {
    let dir = &site.work_tree.dir;
    let deadline = Instant::now() + site.work_tree.budget();
    site.work_tree
        .on_host_or(
            deadline,
            || changes::host::snapshot(dir, store, false, deadline),
            |runner| changes::off_host::snapshot(runner, dir, store, false),
        )
        .map(|snapshot| snapshot.tree)
}

/// Names the files that differ from the snapshot `before`; none when it is
/// still the work tree.
fn changed_since(
    site: &VerifySite,
    store: &Store,
    before: &str,
) -> Result<Option<String>, Failure> {
    let deadline = Instant::now() + site.work_tree.budget();
    let query = ListQuery {
        dir: &site.work_tree.dir,
        store,
        base: Some(before),
        trust_repository: false,
    };
    let listing = site.work_tree.on_host_or(
        deadline,
        || changes::host::list(&query, deadline),
        |runner| changes::off_host::list(runner, &query),
    )?;
    if listing.now == before {
        return Ok(None);
    }
    let mut names: Vec<&str> = listing
        .files
        .iter()
        .take(CHANGED_NAMED)
        .map(|file| file.path.as_str())
        .collect();
    if listing.files.len() > CHANGED_NAMED {
        names.push("…");
    }
    Ok(Some(names.join(", ")))
}

#[cfg(test)]
mod tests;
