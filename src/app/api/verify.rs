//! `verify.*`: runs the checks a repository names in `.herdr/verify.toml`
//! where its agent works. The app thread keeps the runs; workers read the
//! file, take the snapshots and run the commands.

mod auto;
mod standing;
mod status;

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
use crate::terminal::TerminalId;
use crate::verify::exec::{run_check, Outcome, Site};
use crate::verify::{
    busy, Asked, Begun, CheckResult, Definition, Ending, Place, VerifyId, VerifyTable,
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
    /// The work tree as the task found it, for what changed since.
    start: Option<(Store, String)>,
    /// The pane it stands for, when that is off this host.
    remote: Option<(TerminalId, standing::Connection)>,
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
    /// The files of a `verify.status` request were compared.
    Judged {
        request: String,
        respond_to: Sender<String>,
        site: Box<VerifySite>,
        judged: Result<Box<status::Judged>, Failure>,
    },
    /// The files were compared after an agent stopped.
    AutoJudged {
        terminal: TerminalId,
        look: u64,
        asked: Asked,
        site: Box<VerifySite>,
        judged: Result<Box<status::Judged>, Failure>,
    },
    /// Whether folders are in a repository of their own inside a work tree.
    Nested(Vec<((String, String), bool)>),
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
    pub(crate) auto: auto::AutoChecks,
    /// What the server has not told the user yet.
    pub(crate) notices: Vec<VerifyNotice>,
    store: crate::persist::verify::VerifyStore,
    /// Why a cell: reading the standings asks for what is not known yet.
    nested: std::cell::RefCell<standing::NestedTrees>,
    /// Where the agents off this host work, as their own host told.
    remote: HashMap<TerminalId, (standing::Connection, String)>,
    /// Agents off this host the user let a failure reach.
    allowed: HashMap<TerminalId, (crate::detect::Agent, standing::Connection)>,
    places: std::cell::RefCell<standing::PanePlaces>,
}

impl VerifyRuns {
    pub(crate) fn load(persist: bool) -> Self {
        let (table, store) = crate::persist::verify::VerifyStore::open(persist);
        Self {
            table: table.restarted(crate::tasks::unix_ms()),
            active: HashMap::new(),
            auto: auto::AutoChecks::default(),
            notices: Vec::new(),
            store,
            nested: Default::default(),
            remote: HashMap::new(),
            allowed: HashMap::new(),
            places: Default::default(),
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

/// Refuses what only the user may do from the public socket. Why: an agent
/// reaches that socket through the CLI, and would allow its own commands or
/// speak in the user's name. The user's clients come through the client
/// endpoint.
pub(crate) fn public_denial(request: &Request) -> Option<String> {
    let (code, message) = match request.method {
        Method::VerifyAllow(_) => (
            "verify_allow_in_tui",
            "only the user can allow checks, in Herdr itself: choose Run checks in the pane's right-click menu",
        ),
        Method::VerifySendBack(_) => (
            "verify_send_back_in_tui",
            "only the user can send a failure back, in Herdr itself: choose Check results in the pane's right-click menu",
        ),
        _ => return None,
    };
    Some(encode_error(request.id.clone(), code, message))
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
    /// Starts `verify.run` and `verify.status`. Returns false for any other method. Why the answer
    /// waits for the file: a place without checks is an error, not a run.
    pub(crate) fn handle_deferred_verify_api_request(
        &mut self,
        request: Request,
        respond_to: Sender<String>,
        by_user: bool,
    ) -> bool {
        let Request { id, method } = request;
        let params = match method {
            Method::VerifyRun(params) => params,
            Method::VerifyStatus(params) => {
                self.start_verify_status(id, params, respond_to);
                return true;
            }
            _ => return false,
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
        let start = subject.recorded_start();
        let remote = match (&terminal, &subject.work_tree.environment) {
            (Some(terminal), Some(_)) => self
                .connection(terminal)
                // Why not always for a task: its agent may have moved on since.
                .filter(|now| {
                    pane_id.is_some() || now.is_at(&subject.location.id, &subject.work_tree.dir)
                })
                .map(|connection| (terminal.clone(), connection)),
            _ => None,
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
                start,
                remote,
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
            VerifyEvent::Judged {
                request,
                respond_to,
                site,
                judged,
            } => {
                match &judged {
                    Ok(judged) => self.keep_judged(&site, judged),
                    Err(_) => {
                        self.keep_not_judged(&site);
                    }
                }
                let _ = respond_to.send(self.verify_status_response(request, judged));
            }
            VerifyEvent::AutoJudged {
                terminal,
                look,
                asked,
                site,
                judged,
            } => self.begin_auto_verify((terminal, look), asked, *site, judged),
            VerifyEvent::Nested(found) => self.keep_nested(found),
            VerifyEvent::FoundAgain { id, found } => self.resume_verify(id, found),
            VerifyEvent::CheckEnded { id, result } => self.verify.table.add_result(id, result),
            VerifyEvent::Ended { id, ending } => {
                let cancelled = self
                    .verify
                    .active
                    .get(&id)
                    .is_some_and(|active| active.stop.load(Ordering::Relaxed));
                // Why not the worker's: it may have looked before the user cancelled.
                let ending = if cancelled {
                    Ending::stopped(CANCELLED)
                } else {
                    ending
                };
                self.end_verify(id, ending);
            }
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
        self.keep_tree(&site, &place.top);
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
        self.verify.auto.release(Instant::now());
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
            VerifyState::Passed => (
                "checks passed",
                match &run.reason {
                    Some(reason) => format!("{} · {reason}", names()),
                    None => names(),
                },
            ),
            VerifyState::Failed => ("checks failed", run.failure_text().unwrap_or_default()),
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
        let definition = run.definition.clone();
        let mut site = active.site.clone();
        // Why the top: the agent's own directory can be any folder below it.
        site.work_tree.dir = run.place.top.clone();
        let stop = active.stop.clone();
        let event_tx = self.event_tx.clone();
        let spawned = crate::thread_spawn::spawn_named("herdr-verify", move || {
            let tell = |event| {
                let _ = event_tx.blocking_send(crate::events::AppEvent::Verify(Box::new(event)));
            };
            let ending = run_checks(&site, &definition, &stop, |result| {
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
    definition: &Definition,
    stop: &AtomicBool,
    mut ended: impl FnMut(CheckResult),
) -> Ending {
    let store = Store::view(crate::tasks::unix_ms());
    let unknown = |(_, message): Failure| Ending::stopped(message);
    let before = match snapshot(site, &store) {
        Ok(tree) => tree,
        Err(failure) => return unknown(failure),
    };
    // Files the snapshot leaves out, such as large untracked ones.
    let left_out = match compare(site, &store, Some(&before)) {
        Ok(listing) => listing,
        Err(failure) => return unknown(failure),
    };
    for check in &definition.checks {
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
                        guards_changed: false,
                        guards_unknown: false,
                    };
                }
            }
        }
    }
    let after = match compare(site, &store, Some(&before)) {
        Ok(listing) => listing,
        Err((_, message)) => {
            return Ending::stopped(format!(
                "every check passed, but herdr could not tell whether files changed: {message}"
            ))
        }
    };
    let cut = left_out.truncated || after.truncated;
    let left_out = left_out.not_compared;
    let (state, reason) = if after.now != before || after.not_compared != left_out {
        let files = after.files.iter().map(|file| &file.path);
        let appeared = after
            .not_compared
            .iter()
            .filter(|path| !left_out.contains(path));
        let gone = left_out
            .iter()
            .filter(|path| !after.not_compared.contains(path));
        let files = named(files.chain(appeared).chain(gone));
        (
            VerifyState::Changed,
            Some(format!("files changed while the checks ran: {files}")),
        )
    } else if cut {
        // Why not passed: a new file past the end of the list would go unseen.
        (
            VerifyState::Stopped,
            Some(
                "every check passed, but too many files cannot be compared to tell whether they changed"
                    .into(),
            ),
        )
    } else if left_out.is_empty() {
        (VerifyState::Passed, None)
    } else {
        // Why still passed: such a file can lie there for good, and no run
        // would ever pass.
        let files = named(left_out.iter());
        (
            VerifyState::Passed,
            Some(format!("not checked for changes: {files}")),
        )
    };
    let mut guards_changed = false;
    let mut guards_unknown = false;
    let reason = if state == VerifyState::Passed {
        let guards = match since_start(site, &store) {
            Ok(listing) => {
                let files = definition.guarded(&listing.files);
                let mut unseen = listing
                    .not_compared
                    .iter()
                    .filter(|path| definition.is_guard(path))
                    .peekable();
                if !files.is_empty() {
                    guards_changed = true;
                    Some(format!(
                        "also changed: {}{}",
                        named(files.iter()),
                        if listing.truncated { ", …" } else { "" }
                    ))
                } else if unseen.peek().is_some() {
                    guards_unknown = true;
                    Some(format!(
                        "could not tell whether files that decide what passes changed: {}",
                        named(unseen)
                    ))
                } else if listing.truncated {
                    guards_unknown = true;
                    Some(
                        "too many files changed to tell whether one of them decides what passes"
                            .into(),
                    )
                } else if listing.base_lost {
                    // Why not trust the list: it starts at another point, and a
                    // change committed before that point is not in it.
                    guards_unknown = true;
                    Some(
                        "could not tell whether files that decide what passes changed: the files as the task found them are no longer kept"
                            .into(),
                    )
                } else {
                    None
                }
            }
            Err((_, message)) => {
                guards_unknown = true;
                Some(format!(
                    "could not tell whether files that decide what passes changed: {message}"
                ))
            }
        };
        let parts: Vec<String> = reason.into_iter().chain(guards).collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    } else {
        reason
    };
    Ending {
        state,
        tree: Some(before),
        reason,
        guards_changed,
        guards_unknown,
    }
}

fn named<'a>(files: impl Iterator<Item = &'a String>) -> String {
    let mut names: Vec<&str> = files.take(CHANGED_NAMED + 1).map(String::as_str).collect();
    if names.len() > CHANGED_NAMED {
        names[CHANGED_NAMED] = "…";
    }
    names.join(", ")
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

/// What changed since the task was sent, or on the branch.
fn since_start(site: &VerifySite, store: &Store) -> Result<changes::Listing, Failure> {
    match &site.start {
        Some((store, tree)) => compare(site, store, Some(tree)),
        None => compare(site, store, None),
    }
}

/// The work tree now against the snapshot `before`, or against the point where
/// the branch started.
fn compare(
    site: &VerifySite,
    store: &Store,
    before: Option<&str>,
) -> Result<changes::Listing, Failure> {
    let deadline = Instant::now() + site.work_tree.budget();
    let query = ListQuery {
        dir: &site.work_tree.dir,
        store,
        base: before,
        trust_repository: false,
    };
    site.work_tree.on_host_or(
        deadline,
        || changes::host::list(&query, deadline),
        |runner| changes::off_host::list(runner, &query),
    )
}

// Why not on Windows: its host runs no checks.
#[cfg(all(test, unix))]
mod tests;

#[cfg(test)]
mod public_socket_tests {
    use super::*;
    use crate::api::schema::EmptyParams;

    #[test]
    fn an_agent_cannot_allow_checks_over_the_public_socket() {
        let request = |method| Request {
            id: "req".into(),
            method,
        };

        let denied = public_denial(&request(Method::VerifyAllow(VerifyAllowParams {
            verify_id: "v_1".into(),
            definition: "aa".into(),
        })));

        assert!(denied.unwrap().contains("verify_allow_in_tui"));
        assert_eq!(
            public_denial(&request(Method::VerifyList(EmptyParams {}))),
            None
        );
    }
}
