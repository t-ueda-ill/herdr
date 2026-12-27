//! Where each agent's work stands against the checks, and handing a failure
//! back to the agent.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use super::*;
use crate::api::schema::{
    PaneStanding, TaskPurpose, TaskState, TaskSubmitParams, VerifySendBackParams, VerifyStanding,
};
use crate::tasks::{Hold, TaskOrigin};
use crate::verify::Run;

/// Folders remembered at most.
const NESTED_KEPT: usize = 256;
/// How long what an agent's folder was counts. Why: every client and the board
/// ask, and each answer looks at the processes of every agent.
const PLACES_KEPT: Duration = Duration::from_secs(1);

/// What a pane off this host is connected to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Connection {
    pub(super) location: String,
    /// Another one when the pane connects again.
    pub(super) process: Option<u32>,
    /// As the shell there reported it; empty when it does not.
    pub(super) dir: String,
}

impl Connection {
    pub(super) fn is_at(&self, location: &str, dir: &str) -> bool {
        self.location == location && self.dir == dir
    }

    /// Whether it is still the same connection, in any folder.
    fn lasts_as(&self, now: &Self) -> bool {
        self.location == now.location && self.process == now.process
    }
}

/// Where each agent worked a moment ago.
#[derive(Debug, Default)]
pub(super) struct PanePlaces {
    at: Option<Instant>,
    by_terminal: HashMap<TerminalId, (Location, String)>,
}

impl App {
    /// The agents whose work tree has a run, by pane.
    pub(in crate::app::api) fn pane_standings(&self) -> Vec<PaneStanding> {
        // Why first: most servers never run a check, and the board asks often.
        if self.verify.table.iter().next().is_none() {
            return Vec::new();
        }
        self.forget_old_places();
        let agents: Vec<_> = self
            .state
            .workspaces
            .iter()
            .enumerate()
            .flat_map(|(ws_idx, workspace)| {
                workspace.tabs.iter().flat_map(move |tab| {
                    tab.panes
                        .iter()
                        .map(move |(id, pane)| (ws_idx, *id, &pane.attached_terminal_id))
                })
            })
            .filter(|(_, _, terminal)| {
                self.state
                    .terminals
                    .get(*terminal)
                    .is_some_and(|terminal| terminal.effective_agent_label().is_some())
            })
            .filter_map(|(ws_idx, pane, terminal)| {
                let (location, dir) = self.recent_place(ws_idx, pane, terminal)?;
                let top = self.agent_tree(terminal, &location.id, &dir)?;
                let run = self.standing_run(&location.id, top)?;
                Some((self.public_pane_id(ws_idx, pane)?, terminal, run))
            })
            .collect();
        // Why every agent of the tree counts: any of them may have edited it.
        let unsettled: Vec<VerifyId> = agents
            .iter()
            .filter(|(_, terminal, _)| self.verify.auto.is_unsettled(terminal))
            .map(|(_, _, run)| run.id)
            .collect();
        let mut standings: Vec<_> = agents
            .iter()
            .map(|(pane, _, run)| PaneStanding {
                pane_id: pane.clone(),
                verify_id: run.id.public(),
                state: run.state,
                standing: if run.outdated || unsettled.contains(&run.id) {
                    VerifyStanding::Outdated
                } else {
                    VerifyStanding::Current
                },
                guards_changed: run.guards_changed,
                guards_unknown: run.guards_unknown,
                failed: match run.state {
                    VerifyState::Failed => run.failure_text(),
                    VerifyState::Changed => Some("files changed while the checks ran".into()),
                    _ => None,
                },
                sent_back: run
                    .sent_back
                    .filter(|task| self.is_under_way(*task))
                    .map(TaskId::public),
            })
            .collect();
        standings.sort_by(|a, b| a.pane_id.cmp(&b.pane_id));
        standings
    }

    pub(in crate::app::api) fn handle_verify_standings(&self, id: String) -> String {
        encode_success(
            id,
            ResponseResult::VerifyStandings {
                standings: self.pane_standings(),
            },
        )
    }

    fn is_under_way(&self, task: TaskId) -> bool {
        self.send_back_state(task)
            .is_some_and(|state| !state.is_finished())
    }

    /// Why with the purpose: the tasks are saved in a file of their own, and
    /// without it their numbers start over.
    fn send_back_state(&self, task: TaskId) -> Option<TaskState> {
        let task = self.state.tasks.get(task)?;
        (task.purpose == Some(TaskPurpose::CheckFailure)).then_some(task.state)
    }

    fn forget_old_places(&self) {
        let mut places = self.verify.places.borrow_mut();
        if places.at.is_none_or(|at| at.elapsed() >= PLACES_KEPT) {
            places.at = Some(Instant::now());
            places.by_terminal.clear();
        }
    }

    fn recent_place(
        &self,
        ws_idx: usize,
        pane: crate::layout::PaneId,
        terminal: &TerminalId,
    ) -> Option<(Location, String)> {
        if let Some(known) = self.verify.places.borrow().by_terminal.get(terminal) {
            return Some(known.clone());
        }
        let place = self.pane_changes_dir(ws_idx, pane)?;
        self.verify
            .places
            .borrow_mut()
            .by_terminal
            .insert(terminal.clone(), place.clone());
        Some(place)
    }

    /// The top of the checked work tree an agent works in, as far as known.
    /// Why off this host only what its host told: a path cannot tell whether
    /// another repository starts on the way, and each look is a round trip.
    pub(super) fn agent_tree(
        &self,
        terminal: &TerminalId,
        location: &str,
        dir: &str,
    ) -> Option<&str> {
        if location == Location::new(None, None).id {
            let top = self.checked_top(location, dir)?;
            return (self.is_nested(dir, top) == Some(false)).then_some(top);
        }
        let (then, top) = self.verify.remote.get(terminal)?;
        let process = self.terminal_process(terminal);
        (then.location == location && then.dir == dir && then.process == process)
            .then_some(top.as_str())
    }

    fn terminal_process(&self, terminal: &TerminalId) -> Option<u32> {
        let (ws_idx, pane) = self.terminal_pane(terminal)?;
        self.lookup_runtime_sender(ws_idx, pane)?.child_pid()
    }

    pub(super) fn connection(&self, terminal: &TerminalId) -> Option<Connection> {
        let (ws_idx, pane) = self.terminal_pane(terminal)?;
        let (location, dir) = self.pane_changes_dir(ws_idx, pane)?;
        Some(Connection {
            location: location.id,
            process: self.terminal_process(terminal),
            dir,
        })
    }

    /// Keeps the work tree the host of an agent found.
    pub(super) fn keep_tree(&mut self, site: &VerifySite, top: &str) {
        if let Some((terminal, connection)) = &site.remote {
            self.verify
                .remote
                .insert(terminal.clone(), (connection.clone(), top.to_owned()));
        }
    }

    /// The nearest top with a run around a folder.
    fn checked_top(&self, location: &str, dir: &str) -> Option<&str> {
        self.verify
            .table
            .iter()
            .filter(|run| run.place.location.id == location)
            .map(|run| run.place.top.as_str())
            .filter(|top| auto::is_inside(dir, top))
            .max_by_key(|top| top.len())
    }

    fn standing_run(&self, location: &str, top: &str) -> Option<&Run> {
        self.verify
            .table
            .standing(|run| run.place.location.id == location && run.place.top == top)
    }

    /// Keeps what a comparison told about the last run of a work tree.
    pub(super) fn keep_judged(&mut self, site: &VerifySite, judged: &status::Judged) {
        self.keep_tree(site, &judged.place.top);
        if let Some(run) = judged.latest {
            if self.verify.table.set_outdated(run, !judged.current) {
                self.save_verify();
            }
        }
    }

    /// Why outdated when the files could not be compared: herdr cannot vouch
    /// for the result any more, as when the checks file is gone.
    /// Returns that result.
    pub(super) fn keep_not_judged(&mut self, site: &VerifySite) -> Option<VerifyId> {
        let dir = &site.work_tree.dir;
        let top = match &site.remote {
            Some((terminal, then)) => self
                .verify
                .remote
                .get(terminal)
                .filter(|(known, _)| known == then)
                .map(|(_, top)| top.as_str()),
            // Why looked at right here when it is not known yet: nobody would
            // compare these files again.
            None => self.checked_top(&site.location.id, dir).filter(|top| {
                !self
                    .is_nested(dir, top)
                    .unwrap_or_else(|| has_own_repository(dir, top))
            }),
        };
        let run = top
            .and_then(|top| self.standing_run(&site.location.id, top))
            .filter(|run| run.state.is_finished())
            .map(|run| run.id)?;
        if self.verify.table.set_outdated(run, true) {
            self.save_verify();
        }
        Some(run)
    }

    /// Whether an agent just answered a failure the user handed back.
    pub(super) fn follows_send_back(&self, latest: Option<VerifyId>) -> bool {
        latest
            .and_then(|run| self.verify.table.get(run)?.sent_back)
            .and_then(|task| self.send_back_state(task))
            == Some(TaskState::Completed)
    }

    /// Ends the wait for that answer. Why: a run is for what the agent did
    /// about the failure, not for whatever changes later.
    pub(super) fn end_send_back(&mut self, latest: Option<VerifyId>) {
        if let Some(run) = latest {
            self.verify.table.set_sent_back(run, None);
            self.save_verify();
        }
    }

    pub(in crate::app::api) fn handle_verify_send_back(
        &mut self,
        id: String,
        params: VerifySendBackParams,
    ) -> String {
        let Some(run) =
            VerifyId::parse(&params.verify_id).and_then(|run| self.verify.table.get(run))
        else {
            return not_found(id, &params.verify_id);
        };
        let Some(text) = (run.state == VerifyState::Failed)
            .then(|| {
                crate::verify::send_back::message(run, params.note.as_deref().unwrap_or_default())
            })
            .flatten()
        else {
            return encode_error(
                id,
                "verify_not_failed",
                format!("no check failed in {}", params.verify_id),
            );
        };
        let terminal = self
            .parse_pane_id(&params.pane_id)
            .and_then(|(ws_idx, pane)| self.state.terminal_id_for_pane(ws_idx, pane));
        let Some(terminal) = terminal.filter(|terminal| self.works_in(terminal, run)) else {
            return encode_error(
                id,
                "invalid_params",
                format!(
                    "{} did not run where {} is",
                    params.verify_id, params.pane_id
                ),
            );
        };
        let last = self
            .standing_run(&run.place.location.id, &run.place.top)
            .map(|last| last.id);
        if run.outdated || last != Some(run.id) {
            return encode_error(
                id,
                "verify_outdated",
                "files changed since these checks failed; run them again",
            );
        }
        if run.sent_back.is_some_and(|task| self.is_under_way(task)) {
            return encode_error(
                id,
                "verify_sent_back",
                format!("{} was sent back already", params.verify_id),
            );
        }
        let run = run.id;
        let permit = match self.send_back_permit(&terminal, params.allow_off_host) {
            Ok(permit) => permit,
            Err(message) => return encode_error(id, "agent_off_host_undeclared", message),
        };
        let asked_agent = self.agent_there(&terminal);
        // Why always then: its files are about to be compared, and it may have
        // just fixed the failure.
        let hold = if self.verify.auto.is_unsettled(&terminal) {
            Hold::Always
        } else {
            Hold::BehindWork
        };
        let sent = self.submit_task(
            &id,
            TaskSubmitParams {
                target: params.pane_id,
                text,
                key: None,
                result_file: false,
                requested_by: None,
            },
            TaskOrigin {
                purpose: Some(TaskPurpose::CheckFailure),
                off_host_permit: permit,
                asked_agent,
                hold,
            },
        );
        match sent {
            Ok(task) => {
                let lost = self
                    .state
                    .tasks
                    .get(task)
                    .filter(|task| task.state == TaskState::Lost)
                    .map(|task| task.reason.clone().unwrap_or_default());
                if let Some(reason) = lost {
                    return encode_error(id, "verify_not_sent", reason);
                }
                self.verify.table.set_sent_back(run, Some(task));
                self.save_verify();
                self.task_response(id, task)
            }
            Err(response) => response,
        }
    }
}

impl App {
    /// Whether the agent of a terminal works in the work tree of a run now.
    fn works_in(&self, terminal: &TerminalId, run: &Run) -> bool {
        let Some(now) = self.connection(terminal) else {
            return false;
        };
        let top = run.place.top.as_str();
        now.location == run.place.location.id
            && (self.agent_tree(terminal, &now.location, &now.dir) == Some(top)
                // Why looked at right here when it is not known yet: the user
                // waits for this one answer.
                || run.place.location.id == Location::new(None, None).id
                    && self.checked_top(&now.location, &now.dir) == Some(top)
                    && self.is_nested(&now.dir, top).is_none()
                    && !has_own_repository(&now.dir, top))
    }

    /// What lets a failure reach an agent off this host. Why not what allows
    /// other messages, also a declared agent: this one carries what the checks
    /// wrote, and the user was not asked for that.
    fn send_back_permit(
        &mut self,
        terminal: &TerminalId,
        allowed_now: bool,
    ) -> Result<Option<crate::tasks::OffHostPermit>, &'static str> {
        const REFUSED: &str = "the agent runs over ssh or in a container; allow herdr to send it";
        let off_host = self
            .terminal_pane(terminal)
            .and_then(|(ws_idx, pane)| self.lookup_runtime_sender(ws_idx, pane))
            .is_some_and(|runtime| runtime.shell_runs_off_host());
        if !off_host {
            self.verify.allowed.remove(terminal);
            return Ok(None);
        }
        let agent = self
            .state
            .terminals
            .get(terminal)
            .and_then(|terminal| terminal.effective_known_agent());
        let (Some(agent), Some(now)) = (agent, self.connection(terminal)) else {
            return Err(REFUSED);
        };
        let allowed_before = self
            .verify
            .allowed
            .get(terminal)
            .is_some_and(|(allowed, then)| *allowed == agent && then.lasts_as(&now));
        if !(allowed_now || allowed_before) {
            self.verify.allowed.remove(terminal);
            return Err(REFUSED);
        }
        let process = now.process;
        self.verify.allowed.insert(terminal.clone(), (agent, now));
        Ok(Some(crate::tasks::OffHostPermit { agent, process }))
    }

    /// Sends the failures that waited for an agent to stop, or drops those it
    /// has fixed meanwhile. Its files were just compared.
    pub(in crate::app::api) fn settle_send_backs(&mut self, terminal: &TerminalId) {
        for task in self.state.tasks.held(terminal) {
            let run = self
                .verify
                .table
                .iter()
                .find(|run| run.sent_back == Some(task));
            let refused = match run {
                None => Some("the failure is no longer known"),
                Some(run) if !self.works_in(terminal, run) => {
                    Some("the agent works somewhere else now")
                }
                Some(run)
                    if run.outdated
                        || self
                            .standing_run(&run.place.location.id, &run.place.top)
                            .is_none_or(|last| last.id != run.id) =>
                {
                    Some("files changed since the checks failed")
                }
                Some(_) => None,
            };
            match refused {
                Some(reason) => self.drop_held_task(task, reason),
                None => self.release_held_task(task),
            }
        }
    }

    /// Lets what waited behind an ended task go on when its agent never worked,
    /// for then nobody looks at the files.
    pub(in crate::app::api) fn settle_behind(&mut self, task: TaskId) {
        let ended = self
            .state
            .tasks
            .get(task)
            .filter(|task| task.state.is_finished())
            .map(|task| task.terminal.clone());
        if let Some(terminal) = ended {
            if !self.verify.auto.is_unsettled(&terminal) {
                self.settle_send_backs(&terminal);
            }
        }
    }

    /// Tells the user of a failure that did not reach its agent after all.
    pub(in crate::app::api) fn note_lost_send_back(&mut self, task: TaskId) {
        let Some(task) = self.state.tasks.get(task) else {
            return;
        };
        let lost = matches!(
            task.state,
            TaskState::Lost | TaskState::Stalled | TaskState::Cancelled
        );
        // Why not without a reason: the user cancelled it.
        let (true, Some(TaskPurpose::CheckFailure), Some(reason)) =
            (lost, task.purpose, task.reason.clone())
        else {
            return;
        };
        let (task, terminal) = (task.id, task.terminal.clone());
        // Why only then: before that, the answer to the user tells it.
        let run = self
            .verify
            .table
            .iter()
            .find(|run| run.sent_back == Some(task));
        let Some(run) = run else {
            return;
        };
        let folder = run.place.top.rsplit('/').next().unwrap_or_default();
        let notice = VerifyNotice {
            title: "failure not sent back",
            body: format!("{folder} · {reason}"),
            pane_id: self.terminal_public_pane_id(&terminal),
            asks: true,
        };
        self.verify.notices.push(notice);
    }
}

/// A folder and the top of the work tree it may belong to.
type Folder = (String, String);

/// Which folders are in a repository or work tree of their own inside another
/// one. Why kept: clients and the board ask for every agent again and again,
/// and a slow disk must not hold up the server, so only workers look.
#[derive(Debug, Default)]
pub(super) struct NestedTrees {
    known: HashMap<Folder, bool>,
    looking: HashSet<Folder>,
}

#[cfg(all(test, unix))]
impl NestedTrees {
    pub(super) fn looked_at(&self, folders: usize) -> bool {
        self.known.len() == folders
    }
}

impl App {
    /// None until a worker has looked.
    fn is_nested(&self, dir: &str, top: &str) -> Option<bool> {
        if dir == top {
            return Some(false);
        }
        let place = (dir.to_owned(), top.to_owned());
        let known = self.verify.nested.borrow().known.get(&place).copied();
        if known.is_none() {
            self.look_for_nested(vec![place]);
        }
        known
    }

    /// An agent may have made or removed a work tree. What is known stays until
    /// the answer, so no mark blinks.
    pub(super) fn look_again_for_nested(&mut self) {
        let known = &mut self.verify.nested.get_mut().known;
        if known.len() > NESTED_KEPT {
            known.clear();
        }
        let places = known.keys().cloned().collect();
        self.look_for_nested(places);
    }

    fn look_for_nested(&self, mut places: Vec<Folder>) {
        let mut nested = self.verify.nested.borrow_mut();
        places.retain(|place| nested.looking.insert(place.clone()));
        if places.is_empty() {
            return;
        }
        let asked = places.clone();
        let event_tx = self.event_tx.clone();
        let spawned = crate::thread_spawn::spawn_named("herdr-verify-nested", move || {
            let found = places
                .into_iter()
                .map(|(dir, top)| {
                    let nested = has_own_repository(&dir, &top);
                    ((dir, top), nested)
                })
                .collect();
            let _ = event_tx.blocking_send(crate::events::AppEvent::Verify(Box::new(
                VerifyEvent::Nested(found),
            )));
        });
        if let Err(err) = spawned {
            tracing::warn!(err = %err, "failed to spawn verify thread");
            for place in &asked {
                nested.looking.remove(place);
            }
        }
    }

    pub(super) fn keep_nested(&mut self, found: Vec<(Folder, bool)>) {
        let nested = self.verify.nested.get_mut();
        for (place, is_nested) in found {
            nested.looking.remove(&place);
            nested.known.insert(place, is_nested);
        }
    }
}

fn has_own_repository(dir: &str, top: &str) -> bool {
    Path::new(dir)
        .ancestors()
        .take_while(|folder| *folder != Path::new(top))
        .any(|folder| folder.join(".git").exists())
}
