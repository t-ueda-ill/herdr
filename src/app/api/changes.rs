//! `changes.list` and `changes.diff`, and the snapshot taken when a task is
//! sent. The app thread only finds the work tree; Git runs on a worker.

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::api::schema::{ChangeSet, Location, Method, Request, ResponseResult};
use crate::app::App;
use crate::changes::{self, DiffQuery, Failure, ListQuery, Snapshot, Store, TaskBase};
use crate::layout::PaneId;
use crate::offhost::exec::{EnvironmentRunner, Programs};
use crate::offhost::PaneEnvironment;
use crate::tasks::{ResultPlace, TaskId};

use super::responses::{encode_error, encode_success};

const HOST_DEADLINE: Duration = Duration::from_secs(15);

/// A directory in a work tree, and how to reach it.
#[derive(Debug, Clone)]
pub(crate) struct WorkTree {
    pub(super) environment: Option<Box<PaneEnvironment>>,
    pub(super) dir: String,
}

impl WorkTree {
    pub(super) fn budget(&self) -> Duration {
        self.environment.as_ref().map_or(HOST_DEADLINE, |env| {
            env.deadline_budget(false).max(HOST_DEADLINE)
        })
    }

    pub(super) fn on_host_or<T>(
        &self,
        deadline: Instant,
        host: impl FnOnce() -> Result<T, Failure>,
        off_host: impl FnOnce(&EnvironmentRunner<'_>) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        match &self.environment {
            None => host(),
            Some(environment) => {
                super::pane_directory::ensure_platform_supported()?;
                off_host(&EnvironmentRunner {
                    programs: Programs::system(),
                    env: environment,
                    deadline,
                })
            }
        }
    }

    fn snapshot(&self, store: &Store) -> Result<Snapshot, Failure> {
        let deadline = Instant::now() + changes::BASE_DEADLINE;
        let result = self.on_host_or(
            deadline,
            || changes::host::snapshot(&self.dir, store, false, deadline),
            |runner| changes::off_host::snapshot(runner, &self.dir, store, false),
        );
        // Why also after an answer: one that came just past the deadline can
        // hold the agent's first edits, and an error past it is the deadline's.
        if Instant::now() >= deadline {
            return Err((
                "changes_failed",
                format!(
                    "recording the start took longer than {} s",
                    changes::BASE_DEADLINE.as_secs()
                ),
            ));
        }
        result
    }
}

/// What a request compares.
pub(super) struct Subject {
    pub(super) work_tree: WorkTree,
    pub(super) location: Location,
    store: Store,
    base: Option<TaskBase>,
    pub(super) shared_with: Vec<String>,
}

impl Subject {
    /// The work tree as the task found it, when that was recorded.
    pub(super) fn recorded_start(&self) -> Option<(Store, String)> {
        match &self.base {
            Some(TaskBase::Recorded { tree, .. }) => Some((self.store.clone(), tree.clone())),
            _ => None,
        }
    }
}

impl App {
    /// Starts `changes.*`. Returns false for any other method.
    pub(crate) fn handle_deferred_changes_api_request(
        &mut self,
        request: Request,
        respond_to: Sender<String>,
    ) -> bool {
        let Request { id, method } = request;
        let named = match &method {
            Method::ChangesList(params) => (params.task_id.clone(), params.pane_id.clone()),
            Method::ChangesDiff(params) => (params.task_id.clone(), params.pane_id.clone()),
            _ => return false,
        };
        let subject = match named {
            (Some(task), None) => self.task_changes(&task),
            (None, Some(pane)) => self.pane_changes(&pane),
            _ => Err((
                "invalid_params",
                "name either task_id or pane_id".to_owned(),
            )),
        };
        let subject = match subject {
            Ok(subject) => subject,
            Err((code, message)) => {
                let _ = respond_to.send(encode_error(id, code, message));
                return true;
            }
        };
        let Some(permit) = self.try_acquire_directory_slot(&id, &respond_to) else {
            return true;
        };
        let job = (id, method, subject, respond_to, permit);
        let spawned = crate::thread_spawn::spawn_named_with(
            "herdr-changes",
            job,
            |(id, method, subject, respond_to, _permit)| {
                let _ = respond_to.send(match answer(method, subject) {
                    Ok(result) => encode_success(id, result),
                    Err((code, message)) => encode_error(id, code, message),
                });
            },
        );
        if let Err(((id, _, _, respond_to, _), err)) = spawned {
            tracing::warn!(err = %err, "failed to spawn changes thread");
            let _ = respond_to.send(encode_error(
                id,
                "changes_failed",
                format!("could not start the comparison: {err}"),
            ));
        }
        true
    }

    pub(super) fn task_changes(&mut self, task_id: &str) -> Result<Subject, Failure> {
        let not_found = || ("task_not_found", format!("no task {task_id}"));
        let id = TaskId::parse(task_id).ok_or_else(not_found)?;
        self.find_carried_result_place(id);
        let task = self.state.tasks.get(id).ok_or_else(not_found)?;
        if task.submitted_at_ms.is_none() {
            return Err((
                "task_not_sent",
                format!("{task_id} was not sent, so it changed nothing"),
            ));
        }
        let environment = match &task.result_place {
            ResultPlace::Host => None,
            ResultPlace::OffHost(environment) => Some(environment.clone()),
            ResultPlace::Unreachable => {
                return Err((
                    "changes_unavailable",
                    "the task ran on another host and its pane is closed".into(),
                ))
            }
        };
        let base = task.base.clone();
        let location = task.location.clone();
        let terminal = task.terminal.clone();
        // Why the recorded top first: the agent may have changed directory.
        let dir = match &base {
            Some(TaskBase::Recorded { top, .. }) => top.clone(),
            _ => {
                let (ws_idx, pane) = self.terminal_pane(&terminal).ok_or_else(|| {
                    (
                        "changes_unavailable",
                        "the start was not recorded and the task's pane is closed".to_owned(),
                    )
                })?;
                // Why: its directory means nothing where the task ran.
                if self.pane_location(ws_idx, pane) != location {
                    return Err((
                        "changes_unavailable",
                        "the start was not recorded and the task's pane is now elsewhere".into(),
                    ));
                }
                self.pane_work_tree(ws_idx, pane)?.dir
            }
        };
        Ok(Subject {
            work_tree: WorkTree { environment, dir },
            location,
            store: Store::task(id),
            base,
            shared_with: self
                .state
                .tasks
                .sharing_work_tree(id)
                .into_iter()
                .map(TaskId::public)
                .collect(),
        })
    }

    pub(super) fn pane_changes(&self, pane_id: &str) -> Result<Subject, Failure> {
        let (ws_idx, pane) = self
            .parse_pane_id(pane_id)
            .ok_or_else(|| ("pane_not_found", format!("pane not found: {pane_id}")))?;
        Ok(Subject {
            work_tree: self.pane_work_tree(ws_idx, pane)?,
            location: self.pane_location(ws_idx, pane),
            store: Store::view(crate::tasks::unix_ms()),
            base: None,
            shared_with: Vec::new(),
        })
    }

    /// Where a pane works: its location and its directory there, empty when
    /// that is not known. Why not the directory a list starts in: for a
    /// container that is a guess.
    pub(super) fn pane_changes_dir(
        &self,
        ws_idx: usize,
        pane: PaneId,
    ) -> Option<(Location, String)> {
        let dir = match self.running_result_place(ws_idx, pane) {
            ResultPlace::OffHost(_) => {
                let pane_id = self.public_pane_id(ws_idx, pane)?;
                self.pane_target(&pane_id).ok()?.cwd
            }
            _ => self.pane_work_tree(ws_idx, pane).ok().map(|tree| tree.dir),
        };
        Some((self.pane_location(ws_idx, pane), dir.unwrap_or_default()))
    }

    fn pane_location(&self, ws_idx: usize, pane: PaneId) -> Location {
        self.pane_info(ws_idx, pane)
            .and_then(|pane| pane.location)
            .unwrap_or_else(|| Location::new(None, None))
    }

    fn pane_work_tree(&self, ws_idx: usize, pane: PaneId) -> Result<WorkTree, Failure> {
        let gone = || ("pane_not_found", "the pane is gone".to_owned());
        if let ResultPlace::OffHost(environment) = self.running_result_place(ws_idx, pane) {
            let pane_id = self.public_pane_id(ws_idx, pane).ok_or_else(gone)?;
            let target = self.pane_target(&pane_id)?;
            return Ok(WorkTree {
                environment: Some(environment),
                // Empty: the script starts in the login directory.
                dir: target.root.unwrap_or_default(),
            });
        }
        let info = self.pane_info(ws_idx, pane).ok_or_else(gone)?;
        let dir = info.foreground_cwd.or(info.cwd).ok_or_else(|| {
            (
                "changes_unavailable",
                "the pane's directory is not known".to_owned(),
            )
        })?;
        Ok(WorkTree {
            environment: None,
            dir,
        })
    }

    /// Records the work tree as the task finds it. Why the prompt does not
    /// wait: over ssh that would delay every task, while an agent needs
    /// seconds before its first edit; a slow snapshot is dropped instead.
    pub(super) fn start_base_capture(&mut self, task: TaskId) {
        if !self.policy.record_task_bases {
            return;
        }
        let Some(terminal) = self.state.tasks.get(task).map(|task| task.terminal.clone()) else {
            return;
        };
        let work_tree = self
            .terminal_pane(&terminal)
            .ok_or_else(|| ("pane_not_found", "the pane is gone".to_owned()))
            .and_then(|(ws_idx, pane)| self.pane_work_tree(ws_idx, pane));
        let work_tree = match work_tree {
            Ok(work_tree) => work_tree,
            Err((_, reason)) => {
                self.state
                    .tasks
                    .set_base(task, TaskBase::Missing { reason });
                return;
            }
        };
        self.state.tasks.set_base(task, TaskBase::Pending);
        let event_tx = self.event_tx.clone();
        let spawned = crate::thread_spawn::spawn_named("herdr-task-base", move || {
            let result = work_tree
                .snapshot(&Store::task(task))
                .map_err(|(_, reason)| reason);
            let _ =
                event_tx.blocking_send(crate::events::AppEvent::TaskBaseCaptured { task, result });
        });
        if let Err(err) = spawned {
            tracing::warn!(err = %err, "failed to spawn task base thread");
            self.keep_task_base(task, Err(format!("could not start: {err}")));
        }
    }

    pub(crate) fn keep_task_base(&mut self, task: TaskId, result: Result<Snapshot, String>) {
        let base = match result {
            Ok(Snapshot { top, tree }) => TaskBase::Recorded { top, tree },
            Err(reason) => {
                tracing::debug!(task = %task.public(), %reason, "task start not recorded");
                TaskBase::Missing { reason }
            }
        };
        self.state.tasks.set_base(task, base);
        self.schedule_task_save();
    }
}

fn answer(method: Method, subject: Subject) -> Result<ResponseResult, Failure> {
    let deadline = Instant::now() + subject.work_tree.budget();
    let work_tree = &subject.work_tree;
    match method {
        Method::ChangesList(params) => {
            let query = ListQuery {
                dir: &work_tree.dir,
                store: &subject.store,
                base: match &subject.base {
                    Some(TaskBase::Recorded { tree, .. }) => Some(tree),
                    _ => None,
                },
                trust_repository: params.trust_repository,
            };
            let listing = work_tree.on_host_or(
                deadline,
                || changes::host::list(&query, deadline),
                |runner| changes::off_host::list(runner, &query),
            )?;
            let since_reason = if params.task_id.is_none() {
                None
            } else {
                missing_base_reason(subject.base.as_ref(), listing.base_lost)
            };
            Ok(ResponseResult::ChangesList {
                changes: ChangeSet {
                    location: subject.location,
                    top: listing.top,
                    base: listing.base,
                    now: listing.now,
                    since: listing.since,
                    since_reason,
                    shared_with: subject.shared_with,
                    files: listing.files,
                    not_compared: listing.not_compared,
                    truncated: listing.truncated,
                },
            })
        }
        Method::ChangesDiff(params) => {
            let query = DiffQuery {
                dir: &work_tree.dir,
                store: &subject.store,
                base: &params.base,
                now: &params.now,
                path: &params.path,
                old_path: params.old_path.as_deref(),
                trust_repository: params.trust_repository,
            };
            let diff = work_tree.on_host_or(
                deadline,
                || changes::host::diff(&query, deadline),
                |runner| changes::off_host::diff(runner, &query),
            )?;
            Ok(ResponseResult::ChangesDiff {
                path: params.path,
                diff: diff.text,
                truncated: diff.truncated,
            })
        }
        _ => Err(("invalid_request", "not a changes method".into())),
    }
}

fn missing_base_reason(base: Option<&TaskBase>, lost: bool) -> Option<String> {
    match base {
        Some(TaskBase::Recorded { .. }) if !lost => None,
        Some(TaskBase::Recorded { .. }) => {
            Some("the recorded start is no longer in the repository".into())
        }
        Some(TaskBase::Pending) => Some("the start is still being recorded".into()),
        Some(TaskBase::Missing { reason }) => Some(reason.clone()),
        None => Some("the start was not recorded".into()),
    }
}

#[cfg(test)]
mod tests;
