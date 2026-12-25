//! Where each agent's work stands against the checks, and handing a failure
//! back to the agent.

use std::collections::HashSet;
use std::path::Path;

use super::*;
use crate::api::schema::{
    PaneStanding, TaskPurpose, TaskState, TaskSubmitParams, VerifySendBackParams, VerifyStanding,
};
use crate::tasks::TaskOrigin;
use crate::verify::Run;

/// Folders remembered at most.
const NESTED_KEPT: usize = 256;

impl App {
    /// The agents whose work tree has a run, by pane.
    pub(in crate::app::api) fn pane_standings(&self) -> Vec<PaneStanding> {
        // Why first: most servers never run a check, and the board asks often.
        if self.verify.table.iter().next().is_none() {
            return Vec::new();
        }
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
                let (location, dir) = self.pane_changes_dir(ws_idx, pane)?;
                let run = self.run_for(&location.id, &dir)?;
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

    /// The run that speaks for a folder.
    fn run_for(&self, location: &str, dir: &str) -> Option<&Run> {
        self.standing_run(location, self.checked_tree(location, dir)?)
    }

    /// The top of the work tree a folder is in, if it has a run.
    fn checked_tree(&self, location: &str, dir: &str) -> Option<&str> {
        let top = self.checked_top(location, dir)?;
        // Why: work trees are often kept inside their repository, and its
        // checks say nothing about them. Off this host that stays unseen, for
        // each look would be a round trip.
        let is_host = location == Location::new(None, None).id;
        (!is_host || self.is_nested(dir, top) == Some(false)).then_some(top)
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
    pub(super) fn keep_judged(&mut self, judged: &status::Judged) {
        if let Some(run) = judged.latest {
            if self.verify.table.set_outdated(run, !judged.current) {
                self.save_verify();
            }
        }
    }

    /// Why outdated when the files could not be compared: herdr cannot vouch
    /// for the result any more, as when the checks file is gone.
    pub(super) fn keep_not_judged(&mut self, site: &VerifySite) {
        let dir = &site.work_tree.dir;
        let run = self
            .checked_top(&site.location.id, dir)
            // Why looked at right here when it is not known yet: nobody would
            // compare these files again.
            .filter(|top| {
                site.work_tree.environment.is_some()
                    || !self
                        .is_nested(dir, top)
                        .unwrap_or_else(|| has_own_repository(dir, top))
            })
            .and_then(|top| self.standing_run(&site.location.id, top))
            .filter(|run| run.state.is_finished())
            .map(|run| run.id);
        if run.is_some_and(|run| self.verify.table.set_outdated(run, true)) {
            self.save_verify();
        }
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
        let here = |run: &Run| {
            let (ws_idx, pane) = self.parse_pane_id(&params.pane_id)?;
            let (location, dir) = self.pane_changes_dir(ws_idx, pane)?;
            // Why an unknown folder passes: a remote shell need not report
            // where it is, and the user chose this agent.
            let in_tree = dir.is_empty()
                || self.checked_tree(&location.id, &dir) == Some(run.place.top.as_str())
                // Why looked at right here when it is not known yet: the user
                // waits for this one answer.
                || auto::is_inside(&dir, &run.place.top)
                    && self.is_nested(&dir, &run.place.top).is_none()
                    && !has_own_repository(&dir, &run.place.top);
            Some(location.id == run.place.location.id && in_tree)
        };
        if here(run) != Some(true) {
            return encode_error(
                id,
                "invalid_params",
                format!(
                    "{} did not run where {} is",
                    params.verify_id, params.pane_id
                ),
            );
        }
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
        let permit = self.off_host_permit(&params.pane_id, params.allow_off_host);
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
                asked_agent: None,
            },
        );
        match sent {
            Ok(task) => {
                self.verify.table.set_sent_back(run, Some(task));
                self.save_verify();
                self.task_response(id, task)
            }
            Err(response) => response,
        }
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
