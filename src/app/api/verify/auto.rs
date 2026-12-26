//! Looks at the files when an agent stops: whether the last result still holds,
//! and whether to run the checks again. They run by themselves in a repository
//! that asks for it (`auto = true`), and once after a failure the user sent
//! back.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use super::*;
use crate::detect::AgentState;
use crate::layout::PaneId;

/// Why wait: an agent often goes on at once, for a queued prompt or a hook.
pub(crate) const QUIET: Duration = Duration::from_secs(10);

/// Agents by their terminal.
#[derive(Debug, Default)]
pub(crate) struct AutoChecks {
    /// Worked since they were last seen to stop.
    worked: HashSet<TerminalId>,
    /// Stopped; look at their files then.
    due: HashMap<TerminalId, Instant>,
    /// Stopped, but something else was busy in their work tree. Why no timer:
    /// each look can cost an ssh round trip, and an agent can work for hours.
    held: HashSet<TerminalId>,
    /// A worker compares their files. The number tells a later look from one
    /// that began before the agent went on.
    looking: HashMap<TerminalId, u64>,
    looks: u64,
}

impl AutoChecks {
    pub(crate) fn working(&mut self, terminal: &TerminalId) {
        self.due.remove(terminal);
        self.held.remove(terminal);
        self.looking.remove(terminal);
        if !self.worked.contains(terminal) {
            self.worked.insert(terminal.clone());
        }
    }

    pub(crate) fn stopped(&mut self, terminal: &TerminalId, now: Instant) {
        if self.worked.remove(terminal) {
            self.release(now);
            self.due.insert(terminal.clone(), now + QUIET);
        }
    }

    pub(crate) fn closed(&mut self, terminal: &TerminalId, now: Instant) {
        self.worked.remove(terminal);
        self.due.remove(terminal);
        self.held.remove(terminal);
        self.looking.remove(terminal);
        self.release(now);
    }

    /// Lets go of agents that `exists` no longer knows. Why here and not where
    /// a tab or workspace closes: those paths change only the pure state.
    fn drop_missing(&mut self, exists: impl Fn(&TerminalId) -> bool, now: Instant) {
        if self.held.is_empty() {
            return;
        }
        let missing: Vec<_> = self
            .worked
            .iter()
            .filter(|terminal| !exists(terminal))
            .cloned()
            .collect();
        for terminal in missing {
            self.closed(&terminal, now);
        }
    }

    fn look(&mut self, terminal: &TerminalId) -> u64 {
        self.looks += 1;
        self.looking.insert(terminal.clone(), self.looks);
        self.looks
    }

    /// Whether what this look found still counts.
    fn end_look(&mut self, terminal: &TerminalId, look: u64) -> bool {
        let counts = self.looking.get(terminal) == Some(&look);
        if counts {
            self.looking.remove(terminal);
        }
        counts
    }

    /// It may have changed files nobody compared yet.
    pub(in crate::app::api) fn is_unsettled(&self, terminal: &TerminalId) -> bool {
        self.worked.contains(terminal)
            || self.due.contains_key(terminal)
            || self.looking.contains_key(terminal)
    }

    #[cfg(all(test, unix))]
    pub(super) fn is_looking(&self) -> bool {
        !self.looking.is_empty()
    }

    fn hold(&mut self, terminal: TerminalId) {
        self.held.insert(terminal);
    }

    /// Something stopped: what waited for it can look again.
    pub(super) fn release(&mut self, now: Instant) {
        for terminal in self.held.drain() {
            self.due.entry(terminal).or_insert(now + QUIET);
        }
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.due.values().min().copied()
    }

    fn take_due(&mut self, now: Instant) -> Vec<TerminalId> {
        let due: Vec<_> = self
            .due
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(terminal, _)| terminal.clone())
            .collect();
        for terminal in &due {
            self.due.remove(terminal);
        }
        due
    }
}

/// Why an unknown folder counts: a remote shell need not report where it is, and
/// checks that run while an agent edits the same files prove nothing.
fn may_be_inside(dir: &str, top: &str) -> bool {
    dir.is_empty() || is_inside(dir, top)
}

pub(super) fn is_inside(dir: &str, top: &str) -> bool {
    dir.strip_prefix(top)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || top.ends_with('/'))
}

impl App {
    /// Called for every agent status change, so it must stay O(1).
    pub(crate) fn note_agent_for_checks(&mut self, ws_idx: usize, pane_id: PaneId) {
        let Some(terminal) = self
            .state
            .workspaces
            .get(ws_idx)
            .and_then(|workspace| workspace.terminal_id(pane_id))
        else {
            return;
        };
        let Some(state) = self.state.terminals.get(terminal).map(|found| found.state) else {
            return;
        };
        match state {
            // Why blocked too: the agent goes on after the user's answer.
            AgentState::Working | AgentState::Blocked => self.verify.auto.working(terminal),
            AgentState::Idle | AgentState::Unknown => {
                self.verify.auto.stopped(terminal, Instant::now());
            }
        }
    }

    pub(crate) fn start_due_checks(&mut self, now: Instant) {
        let terminals = &self.state.terminals;
        self.verify
            .auto
            .drop_missing(|terminal| terminals.contains_key(terminal), now);
        self.verify
            .remote
            .retain(|terminal, _| terminals.contains_key(terminal));
        self.verify
            .allowed
            .retain(|terminal, _| terminals.contains_key(terminal));
        let due = self.verify.auto.take_due(now);
        if !due.is_empty() {
            self.look_again_for_nested();
        }
        for terminal in due {
            self.look_at_files(terminal, now);
        }
    }

    /// Compares the files of an agent that stopped, on a worker.
    fn look_at_files(&mut self, terminal: TerminalId, now: Instant) {
        let Some(pane) = self.terminal_public_pane_id(&terminal) else {
            return;
        };
        let Ok((asked, site)) = self.verify_site(None, Some(pane)) else {
            return self.settle_send_backs(&terminal);
        };
        let evidence = self.verify.table.evidence(&site.location.id);
        // Why first: most panes have no such repository, and a look at their
        // files would be for nothing.
        let dir = &site.work_tree.dir;
        let has_result = evidence.iter().any(|seen| may_be_inside(dir, &seen.top));
        if !has_result && !self.verify.table.has_auto(&site.location.id) {
            return self.settle_send_backs(&terminal);
        }
        let Ok(permit) = self.directory_read_slots.clone().try_acquire_owned() else {
            self.verify.auto.due.insert(terminal, now + QUIET);
            return;
        };
        let look = self.verify.auto.look(&terminal);
        let event_tx = self.event_tx.clone();
        let looked_at = terminal.clone();
        let spawned = crate::thread_spawn::spawn_named("herdr-verify-auto", move || {
            let _permit = permit;
            let judged = status::judge(&site, &evidence).map(Box::new);
            let _ = event_tx.blocking_send(crate::events::AppEvent::Verify(Box::new(
                VerifyEvent::AutoJudged {
                    terminal,
                    look,
                    asked,
                    site: Box::new(site),
                    judged,
                },
            )));
        });
        if let Err(err) = spawned {
            tracing::warn!(err = %err, "failed to spawn verify thread");
            self.verify.auto.due.insert(looked_at, now + QUIET);
        }
    }

    pub(super) fn begin_auto_verify(
        &mut self,
        (terminal, look): (TerminalId, u64),
        asked: Asked,
        site: VerifySite,
        judged: Result<Box<status::Judged>, Failure>,
    ) {
        if !self.verify.auto.end_look(&terminal, look) || self.terminal_pane(&terminal).is_none() {
            return;
        }
        let judged = match judged {
            Ok(judged) => *judged,
            Err((code, message)) => {
                tracing::debug!(code, %message, "checks not started for a stopped agent");
                let run = self.keep_not_judged(&site);
                if self.follows_send_back(run) {
                    self.end_send_back(run);
                }
                return self.settle_send_backs(&terminal);
            }
        };
        self.keep_judged(&site, &judged);
        self.settle_send_backs(&terminal);
        let answers = self.follows_send_back(judged.latest);
        let allowed = self
            .verify
            .table
            .is_allowed(&judged.place, &judged.definition);
        // Why no question for commands that are not allowed: nobody asked for
        // this run, and it would come back each time an agent stops. After a
        // failure the user sent back they wait for the result, and it comes once.
        if !(answers || judged.definition.auto && allowed) {
            return;
        }
        let latest = self
            .verify
            .table
            .evidence(&judged.place.location.id)
            .into_iter()
            .find(|seen| seen.top == judged.place.top)
            .map(|seen| seen.id);
        // Another run ended while the files were compared.
        if latest != judged.latest {
            self.verify
                .auto
                .due
                .insert(terminal, Instant::now() + QUIET);
            return;
        }
        let wanted = match judged.latest {
            Some(_) => !judged.current,
            None => judged.changed,
        };
        if !wanted {
            if answers {
                self.end_send_back(judged.latest);
            }
            return;
        }
        if self.agent_works_in(&judged.place) {
            return self.verify.auto.hold(terminal);
        }
        let latest = judged.latest;
        let now = crate::tasks::unix_ms();
        match self
            .verify
            .table
            .begin(asked, judged.place, judged.definition, now)
        {
            Begun::Run(id) => {
                // Why here: a run that is cancelled leaves the failure as the
                // last result, and it must not start another one.
                if answers {
                    self.end_send_back(latest);
                }
                self.track_verify(id, site);
                self.start_verify(id);
                self.save_verify();
            }
            Begun::Waiting(id) => {
                self.end_send_back(latest);
                self.track_verify(id, site);
                self.note_verify(id);
                self.save_verify();
            }
            Begun::Existing(_) | Begun::Busy => {
                self.verify.auto.hold(terminal);
            }
        }
    }

    pub(super) fn agent_works_in(&self, place: &Place) -> bool {
        self.state
            .workspaces
            .iter()
            .enumerate()
            .flat_map(|(ws_idx, workspace)| {
                workspace.tabs.iter().flat_map(move |tab| {
                    tab.panes.iter().map(move |(id, pane)| (ws_idx, *id, pane))
                })
            })
            .filter(|(_, _, pane)| {
                self.state
                    .terminals
                    .get(&pane.attached_terminal_id)
                    .is_some_and(|terminal| terminal.state == AgentState::Working)
            })
            .any(|(ws_idx, pane, _)| {
                self.pane_changes_dir(ws_idx, pane)
                    .is_some_and(|(location, dir)| {
                        location.id == place.location.id && may_be_inside(&dir, &place.top)
                    })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal() -> TerminalId {
        TerminalId::alloc()
    }

    #[test]
    fn an_agent_is_looked_at_once_it_was_quiet() {
        let (mut auto, agent, now) = (AutoChecks::default(), terminal(), Instant::now());

        auto.working(&agent);
        auto.stopped(&agent, now);

        assert_eq!(auto.next_deadline(), Some(now + QUIET));
        assert!(auto.take_due(now).is_empty());
        assert_eq!(auto.take_due(now + QUIET), [agent]);
        assert_eq!(auto.next_deadline(), None);
    }

    #[test]
    fn an_agent_that_goes_on_or_never_worked_is_not_looked_at() {
        let (mut auto, agent, now) = (AutoChecks::default(), terminal(), Instant::now());

        auto.stopped(&agent, now);
        assert_eq!(auto.next_deadline(), None);

        auto.working(&agent);
        auto.stopped(&agent, now);
        auto.working(&agent);
        assert_eq!(auto.next_deadline(), None);
    }

    #[test]
    fn a_look_does_not_count_once_its_agent_went_on_or_closed() {
        let (mut auto, agent, now) = (AutoChecks::default(), terminal(), Instant::now());

        let first = auto.look(&agent);
        auto.working(&agent);
        auto.stopped(&agent, now);
        assert!(!auto.end_look(&agent, first));

        let second = auto.look(&agent);
        assert!(!auto.end_look(&agent, first));
        assert!(auto.end_look(&agent, second));

        let third = auto.look(&agent);
        auto.closed(&agent, now);
        assert!(!auto.end_look(&agent, third));
    }

    #[test]
    fn a_held_agent_is_looked_at_again_when_another_one_stops_or_closes() {
        for close in [false, true] {
            let (mut auto, now) = (AutoChecks::default(), Instant::now());
            let (held, other) = (terminal(), terminal());
            auto.working(&other);
            auto.hold(held.clone());
            assert_eq!(auto.next_deadline(), None);

            if close {
                auto.closed(&other, now);
            } else {
                auto.stopped(&other, now);
            }

            assert!(auto.take_due(now + QUIET).contains(&held));
        }
    }

    #[test]
    fn a_folder_with_a_longer_name_is_not_inside() {
        assert!(is_inside("/work/api", "/work/api"));
        assert!(is_inside("/work/api/src", "/work/api"));
        assert!(!is_inside("/work/api2", "/work/api"));
        assert!(is_inside("/work", "/"));
    }
}
