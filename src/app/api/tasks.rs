//! `task.*` methods and the glue that drives `TaskTable` from agent status
//! changes. The table holds the rules; this file only runs its effects.

use crate::api::schema::{
    AgentPromptParams, EventData, EventEnvelope, EventKind, Location, ResponseResult, TaskInfo,
    TaskListParams, TaskSubmitParams, TaskTarget,
};
use crate::app::App;
use crate::tasks::{
    AgentSnapshot, CancelError, Effect, KeyConflict, NewTask, Now, ResultPlace, TaskId, TaskOrigin,
};
use crate::terminal::TerminalId;

use super::super::api_helpers::pane_agent_status;
use super::responses::{encode_error, encode_success};

impl App {
    pub(super) fn handle_task_submit(&mut self, id: String, params: TaskSubmitParams) -> String {
        match self.submit_task(&id, params, TaskOrigin::default()) {
            Ok(task) => self.task_response(id, task),
            Err(response) => response,
        }
    }

    /// Sends or queues a prompt as a task; the error is a whole response.
    pub(super) fn submit_task(
        &mut self,
        id: &str,
        params: TaskSubmitParams,
        origin: TaskOrigin,
    ) -> Result<TaskId, String> {
        let id = id.to_string();
        if let Some(key) = &params.key {
            if key.is_empty() || key.len() > MAX_TASK_KEY_LEN {
                return Err(encode_error(
                    id,
                    "invalid_params",
                    format!("task key must be 1 to {MAX_TASK_KEY_LEN} bytes"),
                ));
            }
            // Why before the agent checks: a retry must get its task back even
            // when the agent now waits for input or its pane is gone.
            match self
                .state
                .tasks
                .find_by_key(key, &params.target, &params.text)
            {
                Ok(Some(task)) => return Ok(task),
                Ok(None) => {}
                Err(conflict) => return Err(task_key_conflict(id, key, conflict)),
            }
        }
        // Why only tasks and not `agent.prompt`: an assist answers its user,
        // and herdr itself sends it lines through `assist.refresh`.
        if self.agent_target_is_assist(&params.target) {
            return Err(encode_error(
                id,
                "assist_not_task_target",
                format!("{} is an assist and does not take tasks", params.target),
            ));
        }
        let prompt = AgentPromptParams {
            target: params.target.clone(),
            text: params.text.clone(),
            wait: None,
        };
        // Why not a separate check: a task must refuse exactly what `agent.prompt` refuses.
        let validated =
            self.validate_permitted_agent_prompt(id.clone(), &prompt, origin.off_host_permit)?;
        let Some(terminal) = self
            .state
            .workspaces
            .get(validated.ws_idx)
            .and_then(|workspace| workspace.terminal_id(validated.pane_id))
            .cloned()
        else {
            return Err(encode_error(
                id,
                "agent_not_found",
                "agent terminal is gone",
            ));
        };
        let Some(agent) =
            self.task_agent_snapshot_at(validated.ws_idx, validated.pane_id, &terminal)
        else {
            return Err(encode_error(
                id,
                "agent_not_found",
                "agent terminal is gone",
            ));
        };
        // Why ignore an unknown pane: the caller may run in a pane of another server.
        let requester = params
            .requested_by
            .as_deref()
            .and_then(|pane| self.parse_pane_id(pane))
            .and_then(|(ws_idx, pane)| self.state.workspaces.get(ws_idx)?.terminal_id(pane))
            .cloned();
        if self.state.tasks.would_cycle(&terminal, requester.as_ref()) {
            return Err(encode_error(
                id,
                "task_cycle",
                format!(
                    "{} already waits for the asking pane; the task would never start",
                    params.target
                ),
            ));
        }
        let location = self
            .pane_info(validated.ws_idx, validated.pane_id)
            .and_then(|pane| pane.location)
            .unwrap_or_else(|| Location::new(None, None));
        // Why not `location`: it comes from saved metadata, and a cold-restored
        // pane can run a host shell while it still names its old container.
        let result_place = self.running_result_place(validated.ws_idx, validated.pane_id);
        let result_dir = if params.result_file {
            match task_result_dir(&result_place) {
                Ok(dir) => Some(dir),
                Err(message) => return Err(encode_error(id, "task_result_folder_unsafe", message)),
            }
        } else {
            None
        };
        let key = params.key.clone();
        let submitted = self.state.tasks.submit_idempotent(
            NewTask {
                terminal,
                target: params.target,
                result_dir,
                result_place,
                location,
                text: params.text,
                key: params.key,
                requester,
                purpose: origin.purpose,
                off_host_permit: origin.off_host_permit,
                asked_agent: origin.asked_agent,
                hold: origin.hold,
            },
            agent,
            task_now(),
        );
        let (task, effects) = match submitted {
            Ok(submitted) => submitted,
            Err(conflict) => {
                return Err(task_key_conflict(
                    id,
                    key.as_deref().unwrap_or_default(),
                    conflict,
                ))
            }
        };
        self.run_task_effects(effects);
        Ok(task)
    }

    pub(super) fn task_response(&self, id: String, task: TaskId) -> String {
        match self.task_info(task) {
            Some(task) => encode_success(id, ResponseResult::TaskInfo { task }),
            None => encode_error(id, "task_not_found", "task was dropped"),
        }
    }

    pub(super) fn handle_task_get(&mut self, id: String, target: TaskTarget) -> String {
        match TaskId::parse(&target.task_id).and_then(|task| self.task_info(task)) {
            Some(task) => encode_success(id, ResponseResult::TaskInfo { task }),
            None => task_not_found(id, &target.task_id),
        }
    }

    /// The pane of the agent a task went to, while it is open.
    pub(super) fn task_pane(&self, task_id: &str) -> Option<String> {
        self.task_info(TaskId::parse(task_id)?)?.pane_id
    }

    /// Cancels a task herdr has not sent.
    pub(super) fn cancel_queued_task(&mut self, task_id: &str) -> Result<(), CancelError> {
        let task = TaskId::parse(task_id).ok_or(CancelError::NotFound)?;
        let effects = self.state.tasks.cancel(task, task_now())?;
        self.run_task_effects(effects);
        Ok(())
    }

    /// The answer `task.cancel` gives when it cannot cancel.
    pub(super) fn cancel_refused(id: String, task_id: &str, err: CancelError) -> String {
        match err {
            CancelError::NotFound => task_not_found(id, task_id),
            CancelError::AlreadySent(state) => encode_error(
                id,
                "task_already_sent",
                format!("task {task_id} is {state:?}; only queued tasks can be cancelled"),
            ),
        }
    }

    pub(super) fn handle_task_list(&mut self, id: String, params: TaskListParams) -> String {
        let tasks = self
            .state
            .tasks
            .iter()
            .filter(|task| {
                params
                    .location
                    .as_deref()
                    .is_none_or(|filter| Location::id_matches(&task.location.id, filter))
            })
            .map(|task| task.id)
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|task| self.task_info(task))
            .collect();
        encode_success(id, ResponseResult::TaskList { tasks })
    }

    pub(super) fn handle_task_cancel(&mut self, id: String, target: TaskTarget) -> String {
        let Some(task) = TaskId::parse(&target.task_id) else {
            return task_not_found(id, &target.task_id);
        };
        if let Err(err) = self.cancel_queued_task(&target.task_id) {
            return Self::cancel_refused(id, &target.task_id, err);
        }
        match self.task_info(task) {
            Some(task) => encode_success(id, ResponseResult::TaskInfo { task }),
            None => task_not_found(id, &target.task_id),
        }
    }

    /// Called for every agent status change. Why not look the pane up from the
    /// terminal: this runs on the detection path, so it must stay O(1).
    pub(crate) fn advance_tasks_for_pane(&mut self, ws_idx: usize, pane_id: crate::layout::PaneId) {
        let Some(terminal) = self
            .state
            .workspaces
            .get(ws_idx)
            .and_then(|workspace| workspace.terminal_id(pane_id))
            .cloned()
        else {
            return;
        };
        if !self.state.tasks.has_lane(&terminal) {
            return;
        }
        let Some(agent) = self.task_agent_snapshot_at(ws_idx, pane_id, &terminal) else {
            return;
        };
        let effects = self
            .state
            .tasks
            .on_agent_status(&terminal, agent, task_now());
        self.run_task_effects(effects);
        // Why here too: its files were compared while nobody could tell whether
        // it was free, and nothing compares them again.
        if !self.verify.auto.is_unsettled(&terminal) {
            self.settle_send_backs(&terminal);
        }
    }

    pub(crate) fn end_tasks_for_terminal(&mut self, terminal: &TerminalId, reason: &str) {
        let effects = self
            .state
            .tasks
            .on_terminal_gone(terminal, reason, task_now());
        self.run_task_effects(effects);
    }

    pub(crate) fn expire_due_tasks(&mut self, now: std::time::Instant) {
        if self
            .state
            .tasks
            .next_deadline()
            .is_none_or(|deadline| deadline > now)
        {
            return;
        }
        let effects = self.state.tasks.on_tick(Now {
            at: now,
            unix_ms: unix_ms(),
        });
        self.run_task_effects(effects);
    }

    pub(crate) fn fail_task_submission(&mut self, task: TaskId, reason: String) {
        let effects = self.state.tasks.submit_failed(task, reason, task_now());
        self.run_task_effects(effects);
    }

    pub(super) fn release_held_task(&mut self, task: TaskId) {
        let effects = self.state.tasks.release(task, task_now());
        self.run_task_effects(effects);
    }

    pub(super) fn drop_held_task(&mut self, task: TaskId, reason: &str) {
        let reason = Some(reason.to_owned());
        if let Ok(effects) = self.state.tasks.drop_queued(task, reason, task_now()) {
            self.run_task_effects(effects);
        }
    }

    fn run_task_effects(&mut self, effects: Vec<crate::tasks::Effect>) {
        let mut pending = std::collections::VecDeque::from(effects);
        while let Some(effect) = pending.pop_front() {
            match effect {
                Effect::Emit(task) => {
                    self.save_finished_screen_tail(task);
                    self.start_result_capture(task);
                    self.schedule_task_save();
                    self.note_lost_send_back(task);
                    self.settle_behind(task);
                    if let Some(task) = self.task_info(task) {
                        self.emit_event(EventEnvelope {
                            event: EventKind::TaskUpdated,
                            data: EventData::TaskUpdated { task },
                        });
                    }
                }
                Effect::Submit(task) => {
                    self.start_base_capture(task);
                    if let Err(reason) = self.write_task_prompt(task) {
                        pending.extend(self.state.tasks.submit_failed(task, reason, task_now()));
                    }
                }
                // Why on this thread: one unlink in the local temp folder, and
                // only when a finished task leaves the kept list.
                Effect::RemoveResultFile(path) => {
                    let path = std::path::Path::new(&path);
                    let _ = std::fs::remove_file(path);
                    // The folder belongs to this task alone.
                    if let Some(folder) = path.parent() {
                        let _ = std::fs::remove_dir(folder);
                    }
                }
            }
        }
    }

    /// Where the pane's shell runs now, as the place of a result file.
    pub(super) fn running_result_place(
        &self,
        ws_idx: usize,
        pane_id: crate::layout::PaneId,
    ) -> ResultPlace {
        match crate::server::client_shell::running_pane_off_host_shell(self, ws_idx, pane_id) {
            Some(crate::server::client_shell::RunningOffHostShell::Container(launch)) => {
                ResultPlace::OffHost(Box::new(crate::offhost::PaneEnvironment::Container(
                    Box::new(launch.clone()),
                )))
            }
            Some(crate::server::client_shell::RunningOffHostShell::Ssh(launch)) => {
                ResultPlace::OffHost(Box::new(crate::offhost::PaneEnvironment::Ssh(
                    launch.clone(),
                )))
            }
            None => ResultPlace::Host,
        }
    }

    /// A task carried over a handoff lost its off-host place with the old
    /// server; the pane that still runs it knows the place again.
    pub(super) fn find_carried_result_place(&mut self, task: TaskId) {
        let Some(terminal) = self
            .state
            .tasks
            .get(task)
            .filter(|task| task.result_place == ResultPlace::Unreachable)
            .map(|task| task.terminal.clone())
        else {
            return;
        };
        let Some((ws_idx, pane_id)) = self.terminal_pane(&terminal) else {
            return;
        };
        if let place @ ResultPlace::OffHost(_) = self.running_result_place(ws_idx, pane_id) {
            self.state.tasks.set_result_place(task, place);
        }
    }

    /// Queues a copy of the result file of a task that just finished, so the
    /// text stays readable after /tmp is cleaned, the host goes away, or
    /// herdr restarts.
    fn start_result_capture(&mut self, task: TaskId) {
        let wanted = self.state.tasks.get(task).is_some_and(|task| {
            task.state.is_finished() && task.saved_result.is_none() && task.result_path.is_some()
        });
        if !wanted {
            return;
        }
        self.find_carried_result_place(task);
        if let Some(dropped) = self.task_captures.enqueue(task) {
            self.state.tasks.settle_capture(dropped);
        }
        self.pump_result_captures();
    }

    /// Starts queued copies while fewer than the limit run.
    pub(crate) fn pump_result_captures(&mut self) {
        while let Some(task) = self.task_captures.next_to_start() {
            let Some(read) = self
                .state
                .tasks
                .get(task)
                .filter(|task| task.saved_result.is_none())
                .and_then(super::task_result::FileRead::of)
            else {
                self.state.tasks.settle_capture(task);
                continue;
            };
            let event_tx = self.event_tx.clone();
            let spawned = crate::thread_spawn::spawn_named("herdr-task-capture", move || {
                let cap = crate::tasks::record::SAVED_RESULT_LIMIT as u64 + 1;
                let result = read.run_prefix(cap);
                let _ = event_tx
                    .blocking_send(crate::events::AppEvent::TaskResultRead { task, result });
            });
            match spawned {
                Ok(_) => self.task_captures.started(),
                Err(err) => {
                    tracing::warn!(err = %err, "failed to spawn task result capture thread");
                    self.state.tasks.settle_capture(task);
                }
            }
        }
    }

    pub(crate) fn keep_task_result(&mut self, task: TaskId, result: Result<Vec<u8>, String>) {
        self.task_captures.finished();
        match result {
            Ok(bytes) => {
                self.state
                    .tasks
                    .save_result(task, crate::tasks::record::SavedResult::from_prefix(bytes));
                self.schedule_task_save();
            }
            // Why not retry: the agent did not write the file, or the host is
            // gone; task.result falls back to the screen either way.
            Err(message) => {
                tracing::debug!(task = %task.public(), err = %message, "task result not copied");
                self.state.tasks.settle_capture(task);
            }
        }
        self.pump_result_captures();
    }

    /// Runs before the next queued task is written, so the tail is this task's.
    fn save_finished_screen_tail(&mut self, task: TaskId) {
        let Some((terminal, finished, sent, saved)) = self.state.tasks.get(task).map(|task| {
            (
                task.terminal.clone(),
                task.state.is_finished(),
                task.submitted_at_ms.is_some(),
                task.screen_tail.is_some(),
            )
        }) else {
            return;
        };
        // Why not a task cancelled in the queue: the screen shows another task.
        if !finished || !sent || saved {
            return;
        }
        if let Some(tail) = self.task_screen_tail(&terminal) {
            self.state.tasks.save_screen_tail(task, tail);
        }
    }

    /// Writes the prompt with the same checks and encoding as `agent.prompt`.
    fn write_task_prompt(&mut self, task: TaskId) -> Result<(), String> {
        // Why here and not only at submit: the task may have waited behind
        // work while another agent or session took the pane.
        if self
            .state
            .tasks
            .get(task)
            .is_some_and(|task| !self.asked_agent_is_there(task))
        {
            return Err("the agent it was meant for is gone".into());
        }
        let (terminal, text, permit) = self
            .state
            .tasks
            .get(task)
            .map(|task| {
                (
                    task.terminal.clone(),
                    task.prompt().into_owned(),
                    task.off_host_permit,
                )
            })
            .ok_or_else(|| "task was dropped".to_string())?;
        let pane = self
            .terminal_public_pane_id(&terminal)
            .ok_or_else(|| "agent pane is gone".to_string())?;
        let prompt = AgentPromptParams {
            target: pane,
            text,
            wait: None,
        };
        let validated = self
            .validate_permitted_agent_prompt(task.public(), &prompt, permit)
            .map_err(|response| response_error_message(&response))?;
        let (_, _, completion) = self
            .submit_agent_prompt(validated, &prompt)
            .map_err(|response| response_error_message(&response))?;
        let event_tx = self.event_tx.clone();
        crate::thread_spawn::spawn_named("herdr-task-submit", move || {
            let reason = match completion.recv() {
                Ok(Ok(())) => return,
                Ok(Err(err)) => err.to_string(),
                Err(_) => "pty actor closed".to_string(),
            };
            let _ =
                event_tx.blocking_send(crate::events::AppEvent::TaskSubmitFailed { task, reason });
        })
        .map(|_| ())
        .map_err(|err| format!("could not watch the prompt write: {err}"))
    }

    fn task_agent_snapshot_at(
        &self,
        ws_idx: usize,
        pane_id: crate::layout::PaneId,
        terminal: &TerminalId,
    ) -> Option<AgentSnapshot> {
        let state = self.state.terminals.get(terminal)?;
        let seen = self.state.workspaces.get(ws_idx)?.pane_state(pane_id)?.seen;
        Some(AgentSnapshot {
            status: pane_agent_status(state.state, seen),
            seq: state.last_agent_state_change_seq.unwrap_or(0),
            hook: state.full_lifecycle_hook_authority_active(),
        })
    }

    fn task_info(&self, task: TaskId) -> Option<TaskInfo> {
        let task = self.state.tasks.get(task)?;
        Some(TaskInfo {
            task_id: task.id.public(),
            state: task.state,
            target: task.target.clone(),
            terminal_id: task.terminal.to_string(),
            pane_id: self.terminal_public_pane_id(&task.terminal),
            location: task.location.clone(),
            text: task.text.clone(),
            evidence: task.evidence,
            created_at_ms: task.created_at_ms,
            submitted_at_ms: task.submitted_at_ms,
            finished_at_ms: task.finished_at_ms,
            reason: task.reason.clone(),
            key: task.key.clone(),
            result_path: task.result_path.clone(),
            requester_terminal_id: task.requester.as_ref().map(ToString::to_string),
            parent_task_id: task.parent.map(TaskId::public),
            purpose: task.purpose,
        })
    }

    pub(super) fn terminal_pane(
        &self,
        terminal: &TerminalId,
    ) -> Option<(usize, crate::layout::PaneId)> {
        self.terminal_target_for_terminal_id(terminal.as_str())
            .map(|target| (target.ws_idx, target.pane_id))
    }

    pub(super) fn terminal_public_pane_id(&self, terminal: &TerminalId) -> Option<String> {
        let (ws_idx, pane_id) = self.terminal_pane(terminal)?;
        self.public_pane_id(ws_idx, pane_id)
    }
}

const MAX_TASK_KEY_LEN: usize = 256;

fn task_key_conflict(id: String, key: &str, conflict: KeyConflict) -> String {
    encode_error(
        id,
        "task_key_conflict",
        format!(
            "key {key} belongs to {} with another target or text",
            conflict.existing.public()
        ),
    )
}

/// A new folder directly in the temp folder for each task. Why new: an
/// existing folder could be another user's. Why not a shared parent such as
/// `/tmp/herdr-task/`: its owner could swap our folder, while the sticky temp
/// folder lets only us remove ours. Why per task: task numbers restart with
/// the server, so an old run's `t_1.md` must not answer for a new `t_1`.
fn task_result_dir(place: &ResultPlace) -> Result<String, String> {
    match place {
        ResultPlace::Host => {
            let dir = std::env::temp_dir()
                .join(format!("herdr-task-{}", crate::tasks::unguessable_name()));
            crate::platform::create_private_dir(&dir)
                .map_err(|err| format!("cannot create the task result folder: {err}"))?;
            Ok(dir.display().to_string())
        }
        ResultPlace::OffHost(_) => Ok(remote_result_dir()),
        // Why an error: only tasks restored from the file have this place.
        ResultPlace::Unreachable => Err("the task's host is not known".to_string()),
    }
}

/// One folder per task: other users of the remote host must neither share it
/// nor learn its name. Why not the pane's directory: the result must not land
/// in the repository.
fn remote_result_dir() -> String {
    format!("/tmp/herdr-task-{}", crate::tasks::unguessable_name())
}

fn task_not_found(id: String, task_id: &str) -> String {
    encode_error(id, "task_not_found", format!("no task {task_id}"))
}

fn response_error_message(response: &str) -> String {
    serde_json::from_str::<serde_json::Value>(response)
        .ok()
        .and_then(|value| value["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| response.to_string())
}

use crate::tasks::unix_ms;

fn task_now() -> Now {
    Now {
        at: std::time::Instant::now(),
        unix_ms: unix_ms(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bytes::Bytes;

    use super::*;
    use crate::api::schema::{
        ErrorResponse, SuccessResponse, TaskEvidence, TaskResult, TaskResultSource, TaskState,
    };
    use crate::config::Config;
    use crate::detect::{Agent, AgentState};
    use crate::events::AppEvent;
    use crate::workspace::Workspace;

    struct Fixture {
        app: App,
        pane_id: crate::layout::PaneId,
        pty: tokio::sync::mpsc::Receiver<Bytes>,
    }

    fn fixture(state: AgentState) -> Fixture {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![Workspace::test_new("agent")];
        app.state.ensure_test_terminals();
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.mode = crate::app::Mode::Terminal;
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let state_ref = app.state.terminals.get_mut(&terminal).unwrap();
        state_ref.set_agent_name("reviewer".into());
        state_ref.set_detected_state(Some(Agent::OpenCode), state);
        let (runtime, pty) =
            crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(
                80, 24, 0, b"", 8,
            );
        app.state.insert_test_runtime(pane_id, runtime);
        Fixture { app, pane_id, pty }
    }

    impl Fixture {
        fn submit(&mut self, text: &str) -> TaskInfo {
            self.submit_keyed(text, None)
        }

        fn submit_raw(&mut self, text: &str, key: Option<&str>, result_file: bool) -> String {
            self.submit_params(TaskSubmitParams {
                target: "reviewer".into(),
                text: text.into(),
                key: key.map(str::to_string),
                result_file,
                requested_by: None,
            })
        }

        fn submit_params(&mut self, params: TaskSubmitParams) -> String {
            self.app.handle_task_submit("req".into(), params)
        }

        fn own_pane(&self) -> String {
            self.app
                .public_pane_id(0, self.pane_id)
                .expect("public pane id")
        }

        fn submit_with(&mut self, text: &str, result_file: bool) -> TaskInfo {
            let response = self.submit_raw(text, None, result_file);
            Self::task_of(&response)
        }

        fn submit_keyed(&mut self, text: &str, key: Option<&str>) -> TaskInfo {
            let response = self.submit_raw(text, key, false);
            Self::task_of(&response)
        }

        fn task_of(response: &str) -> TaskInfo {
            let success: SuccessResponse = serde_json::from_str(response)
                .unwrap_or_else(|_| panic!("task.submit failed: {response}"));
            let ResponseResult::TaskInfo { task } = success.result else {
                panic!("expected task info: {response}");
            };
            task
        }

        fn get(&mut self, task_id: &str) -> TaskInfo {
            let response = self.app.handle_task_get(
                "req".into(),
                TaskTarget {
                    task_id: task_id.into(),
                },
            );
            let success: SuccessResponse = serde_json::from_str(&response).unwrap();
            let ResponseResult::TaskInfo { task } = success.result else {
                panic!("expected task info: {response}");
            };
            task
        }

        fn agent_becomes(&mut self, state: AgentState) {
            self.app.handle_internal_event(AppEvent::StateChanged {
                pane_id: self.pane_id,
                agent: Some(Agent::OpenCode),
                state,
                visible_blocker: state == AgentState::Blocked,
                visible_working: state == AgentState::Working,
                process_exited: false,
                observed_at: std::time::Instant::now(),
            });
        }

        fn written_text(&mut self) -> Vec<u8> {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            let mut written = Vec::new();
            while std::time::Instant::now() < deadline {
                while let Ok(bytes) = self.pty.try_recv() {
                    written.extend_from_slice(&bytes);
                }
                if written.ends_with(b"\r") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            written
        }

        fn result(&mut self, task_id: &str) -> Result<TaskResult, ErrorResponse> {
            let (tx, rx) = std::sync::mpsc::channel();
            let handled = self.app.handle_deferred_task_api_request(
                crate::api::schema::Request {
                    id: "req".into(),
                    method: crate::api::schema::Method::TaskResult(TaskTarget {
                        task_id: task_id.into(),
                    }),
                },
                tx,
            );
            assert!(handled, "task.result was not taken");
            let response = rx
                .recv_timeout(Duration::from_secs(5))
                .expect("task.result answered");
            match serde_json::from_str::<SuccessResponse>(&response) {
                Ok(success) => match success.result {
                    ResponseResult::TaskResult { result } => Ok(result),
                    _ => panic!("expected task result: {response}"),
                },
                Err(_) => Err(serde_json::from_str(&response)
                    .unwrap_or_else(|_| panic!("unexpected response: {response}"))),
            }
        }

        /// Lets the capture worker report back, as the app loop would.
        fn wait_for_saved_result(&mut self, task_id: &str) {
            let id = crate::tasks::TaskId::parse(task_id).expect("task id");
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                self.app.drain_all_internal_events();
                if self
                    .app
                    .state
                    .tasks
                    .get(id)
                    .is_some_and(|task| task.saved_result.is_some())
                {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the result of {task_id} was not copied");
        }

        fn pane_prints(&self, bytes: &[u8]) {
            self.app
                .state
                .runtime_for_pane_in_workspace(&self.app.terminal_runtimes, 0, self.pane_id)
                .expect("pane runtime")
                .test_process_pty_bytes(bytes);
        }

        fn task_events(&self) -> Vec<TaskInfo> {
            self.app
                .event_hub
                .events_after(0)
                .into_iter()
                .filter_map(|(_, event)| match event.data {
                    EventData::TaskUpdated { task } => Some(task),
                    _ => None,
                })
                .collect()
        }
    }

    fn read_board(fixture: &mut Fixture) -> crate::api::schema::PluginViewSnapshot {
        let response = fixture.app.handle_api_request(crate::api::schema::Request {
            id: "read".into(),
            method: crate::api::schema::Method::PluginViewRead(
                crate::api::schema::PluginViewReadParams {
                    view: "herdr.board".into(),
                    since_revision: None,
                },
            ),
        });
        let success: SuccessResponse = serde_json::from_str(&response)
            .unwrap_or_else(|_| panic!("the board was refused: {response}"));
        let ResponseResult::PluginView { view } = success.result else {
            panic!("expected a view: {response}");
        };
        view
    }

    /// Each column's title with the labels of its cards.
    fn board_columns(view: &crate::api::schema::PluginViewSnapshot) -> Vec<(String, Vec<String>)> {
        let Some(crate::api::schema::PluginViewContent::Board { columns }) = &view.content else {
            panic!("expected a board: {view:?}");
        };
        columns
            .iter()
            .map(|column| {
                let labels = column.items.iter().map(|item| item.label.clone()).collect();
                (column.title.clone(), labels)
            })
            .collect()
    }

    fn choose_on_board(
        fixture: &mut Fixture,
        item_id: &str,
        revision: u64,
        onto: Option<&str>,
    ) -> String {
        fixture.app.handle_api_request(crate::api::schema::Request {
            id: "select".into(),
            method: crate::api::schema::Method::PluginViewSelect(
                crate::api::schema::PluginViewSelectParams {
                    view: "herdr.board".into(),
                    item_id: item_id.into(),
                    revision: Some(revision),
                    move_to: onto.map(|column| crate::api::schema::PluginViewMoveTarget {
                        parent_id: Some(column.into()),
                        before_id: None,
                    }),
                    ..Default::default()
                },
            ),
        })
    }

    #[tokio::test]
    async fn the_board_shows_task_columns_only_while_tasks_need_them() {
        let mut fixture = fixture(AgentState::Working);
        let titles = |view: &crate::api::schema::PluginViewSnapshot| -> Vec<String> {
            board_columns(view)
                .into_iter()
                .map(|(title, _)| title)
                .collect()
        };
        let idle = read_board(&mut fixture);
        assert_eq!(
            titles(&idle),
            ["Needs you", "Answered", "Running", "Finished"]
        );
        assert_eq!(board_columns(&idle)[2].1.len(), 1, "the working agent");
        assert_eq!(read_board(&mut fixture).revision, idle.revision);

        let waiting = fixture.submit("fix the test\nwith care");
        assert_eq!(waiting.state, TaskState::Queued);
        let view = read_board(&mut fixture);
        assert!(view.revision > idle.revision);
        let columns = board_columns(&view);
        assert_eq!(
            titles(&view),
            [
                "Needs you",
                "Answered",
                "Waiting",
                "Running",
                "Stalled",
                "Finished"
            ]
        );
        assert_eq!(columns[2].1, ["fix the test"]);
        assert_eq!(columns[3].1.len(), 1, "the agent keeps its own card");
    }

    #[tokio::test]
    async fn an_agent_on_a_task_shows_as_the_task_in_its_space() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit("fix the test");
        assert_eq!(task.state, TaskState::Submitted);
        let view = read_board(&mut fixture);
        let Some(crate::api::schema::PluginViewContent::Board { columns }) = &view.content else {
            panic!("expected a board: {view:?}");
        };
        let cards: Vec<&crate::api::schema::PluginViewItem> =
            columns.iter().flat_map(|column| &column.items).collect();
        let ids: Vec<&str> = cards.iter().map(|card| card.id.as_str()).collect();
        assert_eq!(ids, [task.task_id.as_str()], "no card of its own");
        assert_eq!(
            cards[0].badges[0].text, "agent",
            "its space, not its target"
        );
    }

    #[tokio::test]
    async fn a_waiting_task_dropped_on_stalled_is_cancelled_and_no_other_drop_acts() {
        let mut fixture = fixture(AgentState::Working);
        let task = fixture.submit("fix");
        let revision = read_board(&mut fixture).revision;
        choose_on_board(&mut fixture, &task.task_id, revision, Some("finished"));
        assert_eq!(fixture.get(&task.task_id).state, TaskState::Queued);
        let stale = choose_on_board(&mut fixture, &task.task_id, revision - 1, Some("stalled"));
        assert!(stale.contains("plugin_view_changed"), "{stale}");
        choose_on_board(&mut fixture, &task.task_id, revision, Some("stalled"));
        assert_eq!(fixture.get(&task.task_id).state, TaskState::Cancelled);
    }

    #[tokio::test]
    async fn a_sent_task_runs_on_the_board_and_a_drop_on_stalled_says_it_stays() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit("fix");
        assert_eq!(task.state, TaskState::Submitted);
        let view = read_board(&mut fixture);
        let Some(crate::api::schema::PluginViewContent::Board { columns }) = &view.content else {
            panic!("expected a board: {view:?}");
        };
        let running = columns
            .iter()
            .find(|column| column.id == "running")
            .unwrap();
        assert_eq!(running.items[0].id, task.task_id);
        assert!(columns.iter().all(|column| column.id != "queued"));
        let refused = choose_on_board(&mut fixture, &task.task_id, view.revision, Some("stalled"));
        assert!(refused.contains("task_already_sent"), "{refused}");
    }

    #[tokio::test]
    async fn a_finished_task_dropped_on_stalled_stays_quiet() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit("fix");
        fixture.agent_becomes(AgentState::Working);
        fixture.agent_becomes(AgentState::Idle);
        assert_eq!(fixture.get(&task.task_id).state, TaskState::Completed);
        let revision = read_board(&mut fixture).revision;
        let again = choose_on_board(&mut fixture, &task.task_id, revision, Some("stalled"));
        assert!(again.contains("plugin_view_selected"), "{again}");
    }

    #[tokio::test]
    async fn a_click_on_a_card_focuses_its_agent() {
        let mut fixture = fixture(AgentState::Idle);
        fixture
            .app
            .state
            .workspaces
            .push(Workspace::test_new("other"));
        fixture.app.state.ensure_test_terminals();
        for click_the_task in [false, true] {
            let item = if click_the_task {
                fixture.submit("fix").task_id
            } else {
                fixture.own_pane()
            };
            fixture.app.state.active = Some(1);
            let revision = read_board(&mut fixture).revision;
            let chosen = choose_on_board(&mut fixture, &item, revision, None);
            assert!(chosen.contains("plugin_view_selected"), "{chosen}");
            assert_eq!(fixture.app.state.active, Some(0), "{item}");
        }
    }

    #[tokio::test]
    async fn a_task_for_an_idle_agent_writes_the_prompt_and_reports_submitted() {
        let mut fixture = fixture(AgentState::Idle);

        let task = fixture.submit("fix the test");

        assert_eq!(task.state, TaskState::Submitted);
        assert_eq!(task.location.id, "local");
        assert!(task.task_id.starts_with("t_"));
        assert_eq!(fixture.written_text(), b"fix the test\r");
        assert_eq!(
            fixture.task_events().last().map(|task| task.state),
            Some(TaskState::Submitted)
        );
    }

    #[tokio::test]
    async fn the_agent_working_then_idle_runs_then_completes_the_task() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit("fix");

        fixture.agent_becomes(AgentState::Working);
        let running = fixture.get(&task.task_id);
        assert_eq!(running.state, TaskState::Running);
        assert_eq!(running.evidence, Some(TaskEvidence::Screen));

        fixture.agent_becomes(AgentState::Idle);
        assert_eq!(fixture.get(&task.task_id).state, TaskState::Completed);
        let states: Vec<_> = fixture
            .task_events()
            .into_iter()
            .map(|task| task.state)
            .collect();
        assert_eq!(
            states,
            [
                TaskState::Submitted,
                TaskState::Running,
                TaskState::Completed
            ]
        );
    }

    #[tokio::test]
    async fn a_task_for_a_working_agent_waits_until_the_agent_is_idle() {
        let mut fixture = fixture(AgentState::Working);

        let task = fixture.submit("next");
        assert_eq!(task.state, TaskState::Queued);
        assert!(
            fixture.pty.try_recv().is_err(),
            "nothing is written while queued"
        );

        fixture.agent_becomes(AgentState::Idle);

        assert_eq!(fixture.get(&task.task_id).state, TaskState::Submitted);
        assert_eq!(fixture.written_text(), b"next\r");
    }

    #[tokio::test]
    async fn a_blocked_agent_refuses_the_task_like_agent_prompt() {
        let mut fixture = fixture(AgentState::Blocked);

        let response = fixture.app.handle_task_submit(
            "req".into(),
            TaskSubmitParams {
                target: "reviewer".into(),
                text: "x".into(),
                key: None,
                result_file: false,
                requested_by: None,
            },
        );

        let error: ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "agent_blocked");
        assert_eq!(fixture.app.state.tasks.iter().count(), 0);
    }

    #[tokio::test]
    async fn no_reaction_in_five_seconds_stalls_the_task() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit("fix");

        fixture
            .app
            .expire_due_tasks(std::time::Instant::now() + crate::tasks::ACCEPT_TIMEOUT);

        let stalled = fixture.get(&task.task_id);
        assert_eq!(stalled.state, TaskState::Stalled);
        assert!(stalled.reason.is_some());
    }

    #[tokio::test]
    async fn closing_the_pane_loses_the_task() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit("fix");
        let pane = fixture.app.public_pane_id(0, fixture.pane_id).unwrap();

        fixture.app.handle_pane_close(
            "req".into(),
            crate::api::schema::PaneTarget { pane_id: pane },
        );

        let lost = fixture.get(&task.task_id);
        assert_eq!(lost.state, TaskState::Lost);
        assert_eq!(lost.reason.as_deref(), Some("pane closed"));
    }

    #[tokio::test]
    async fn a_sent_task_cannot_be_cancelled() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit("fix");

        let response = fixture.app.handle_task_cancel(
            "req".into(),
            TaskTarget {
                task_id: task.task_id,
            },
        );

        let error: ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "task_already_sent");
    }

    #[tokio::test]
    async fn task_list_keeps_only_the_requested_location() {
        let mut fixture = fixture(AgentState::Working);
        fixture.submit("one");

        let list = |fixture: &mut Fixture, location: &str| {
            let response = fixture.app.handle_task_list(
                "req".into(),
                TaskListParams {
                    location: Some(location.into()),
                },
            );
            let success: SuccessResponse = serde_json::from_str(&response).unwrap();
            let ResponseResult::TaskList { tasks } = success.result else {
                panic!("expected task list");
            };
            tasks.len()
        };

        assert_eq!(list(&mut fixture, "local"), 1);
        assert_eq!(list(&mut fixture, "ssh:devbox"), 0);
    }

    #[tokio::test]
    async fn an_unknown_task_id_is_not_found() {
        let mut fixture = fixture(AgentState::Idle);

        let response = fixture.app.handle_task_get(
            "req".into(),
            TaskTarget {
                task_id: "t_99".into(),
            },
        );

        let error: ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "task_not_found");
    }

    #[tokio::test]
    async fn retrying_with_the_same_key_writes_the_prompt_once() {
        let mut fixture = fixture(AgentState::Idle);
        let first = fixture.submit_keyed("fix", Some("run/1"));
        assert_eq!(fixture.written_text(), b"fix\r");

        let again = fixture.submit_keyed("fix", Some("run/1"));

        assert_eq!(again.task_id, first.task_id);
        assert_eq!(again.key.as_deref(), Some("run/1"));
        std::thread::sleep(Duration::from_millis(50));
        assert!(
            fixture.pty.try_recv().is_err(),
            "the prompt was written twice"
        );
    }

    #[tokio::test]
    async fn retrying_while_the_agent_is_blocked_returns_the_waiting_task() {
        let mut fixture = fixture(AgentState::Idle);
        let first = fixture.submit_keyed("fix", Some("run/1"));
        fixture.agent_becomes(AgentState::Blocked);

        let again = fixture.submit_keyed("fix", Some("run/1"));

        assert_eq!(again.task_id, first.task_id);
        assert_eq!(again.state, TaskState::NeedsInput);
    }

    #[tokio::test]
    async fn a_key_reused_for_another_prompt_is_refused() {
        let mut fixture = fixture(AgentState::Idle);
        let first = fixture.submit_keyed("fix", Some("run/1"));

        let response = fixture.submit_raw("something else", Some("run/1"), false);

        let error: ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "task_key_conflict");
        assert!(error.error.message.contains(&first.task_id), "{response}");
    }

    #[tokio::test]
    async fn an_empty_key_is_refused() {
        let mut fixture = fixture(AgentState::Idle);

        let response = fixture.submit_raw("fix", Some(""), false);

        let error: ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "invalid_params");
    }

    #[tokio::test]
    async fn a_result_file_task_asks_for_its_file_in_the_prompt() {
        let mut fixture = fixture(AgentState::Idle);

        let task = fixture.submit_with("plan the fix", true);

        let path = task.result_path.clone().expect("result path");
        let folder = std::path::Path::new(&path).parent().expect("result folder");
        assert_eq!(folder.parent(), Some(std::env::temp_dir().as_path()));
        let name = folder.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("herdr-task-"), "{name}");
        assert!(path.ends_with(&format!("{}.md", task.task_id)), "{path}");
        let written = String::from_utf8_lossy(&fixture.written_text()).into_owned();
        assert!(written.starts_with("plan the fix"), "{written:?}");
        assert!(written.contains(&path), "{written:?}");
        assert_eq!(task.text, "plan the fix");
    }

    #[tokio::test]
    async fn the_result_of_an_unfinished_task_is_refused() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit("fix");

        let error = fixture.result(&task.task_id).unwrap_err();

        assert_eq!(error.error.code, "task_not_finished");
    }

    #[tokio::test]
    async fn the_result_of_an_unknown_task_is_not_found() {
        let mut fixture = fixture(AgentState::Idle);

        let error = fixture.result("t_404").unwrap_err();

        assert_eq!(error.error.code, "task_not_found");
    }

    #[tokio::test]
    async fn a_finished_task_returns_the_text_of_its_result_file() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit_with("plan", true);
        fixture.agent_becomes(AgentState::Working);
        fixture.agent_becomes(AgentState::Idle);
        let path = std::path::PathBuf::from(task.result_path.clone().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "## plan\n1. fix the token check\n").unwrap();

        let result = fixture.result(&task.task_id);
        let _ = std::fs::remove_file(&path);

        let result = result.expect("task result");
        assert_eq!(result.source, TaskResultSource::File);
        assert_eq!(result.text, "## plan\n1. fix the token check\n");
        assert_eq!(result.path.as_deref(), task.result_path.as_deref());
    }

    #[tokio::test]
    async fn a_result_file_is_copied_when_the_task_finishes_and_outlives_the_file() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit_with("plan", true);
        fixture.agent_becomes(AgentState::Working);
        let path = std::path::PathBuf::from(task.result_path.clone().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "VERDICT: approve\n").unwrap();
        fixture.agent_becomes(AgentState::Idle);

        fixture.wait_for_saved_result(&task.task_id);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(path.parent().unwrap());
        let result = fixture.result(&task.task_id).expect("task result");

        assert_eq!(result.source, TaskResultSource::File);
        assert_eq!(result.text, "VERDICT: approve\n");
        assert!(!result.truncated);
    }

    #[tokio::test]
    async fn a_result_file_past_the_viewer_limit_is_copied_from_its_start() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit_with("plan", true);
        fixture.agent_becomes(AgentState::Working);
        let path = std::path::PathBuf::from(task.result_path.clone().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let size = crate::files::MAX_TEXT_BYTES as usize + 1;
        std::fs::write(&path, "x".repeat(size)).unwrap();
        fixture.agent_becomes(AgentState::Idle);

        fixture.wait_for_saved_result(&task.task_id);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(path.parent().unwrap());
        let result = fixture.result(&task.task_id).expect("task result");

        assert!(result.truncated);
        assert_eq!(result.text.len(), crate::tasks::record::SAVED_RESULT_LIMIT);
    }

    #[tokio::test]
    async fn a_finished_task_without_a_result_file_returns_the_screen_tail() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit("fix");
        fixture.agent_becomes(AgentState::Working);
        fixture.agent_becomes(AgentState::Idle);

        let result = fixture.result(&task.task_id).expect("task result");

        assert_eq!(result.source, TaskResultSource::Screen);
        assert_eq!(result.path, None);
    }

    #[tokio::test]
    async fn a_missing_result_file_falls_back_to_the_screen_tail() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit_with("plan", true);
        fixture.agent_becomes(AgentState::Working);
        fixture.agent_becomes(AgentState::Idle);

        let result = fixture.result(&task.task_id).expect("task result");

        assert_eq!(result.source, TaskResultSource::Screen);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_local_result_folder_is_made_for_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let mut fixture = fixture(AgentState::Idle);

        let task = fixture.submit_with("plan", true);

        let path = std::path::PathBuf::from(task.result_path.unwrap());
        let folder = path.parent().unwrap();
        let mode = std::fs::metadata(folder).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir(folder);
        assert_eq!(mode, 0o700);
    }

    #[tokio::test]
    async fn an_agent_asking_its_own_pane_is_refused_as_a_cycle() {
        let mut fixture = fixture(AgentState::Idle);
        let own = fixture.own_pane();

        let response = fixture.submit_params(TaskSubmitParams {
            target: "reviewer".into(),
            text: "fix".into(),
            key: None,
            result_file: false,
            requested_by: Some(own),
        });

        let error: ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "task_cycle");
        assert!(fixture.task_events().is_empty());
    }

    #[tokio::test]
    async fn an_unknown_requester_pane_records_no_requester() {
        let mut fixture = fixture(AgentState::Idle);

        let response = fixture.submit_params(TaskSubmitParams {
            target: "reviewer".into(),
            text: "fix".into(),
            key: None,
            result_file: false,
            requested_by: Some("w_missing:p_9".into()),
        });

        let task = Fixture::task_of(&response);
        assert_eq!(task.requester_terminal_id, None);
        assert_eq!(task.parent_task_id, None);
    }

    #[tokio::test]
    async fn the_screen_fallback_is_the_tail_saved_when_the_task_finished() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit("fix");
        fixture.pane_prints(b"answer of the first task\r\n");
        fixture.agent_becomes(AgentState::Working);
        fixture.agent_becomes(AgentState::Idle);
        fixture.pane_prints(b"output of a later turn\r\n");

        let result = fixture.result(&task.task_id).expect("task result");

        assert_eq!(result.source, TaskResultSource::Screen);
        assert!(
            result.text.contains("answer of the first task"),
            "{:?}",
            result.text
        );
        assert!(!result.text.contains("later turn"), "{:?}", result.text);
    }

    #[tokio::test]
    async fn a_result_read_waits_for_a_free_read_slot() {
        let mut fixture = fixture(AgentState::Idle);
        let task = fixture.submit_with("plan", true);
        fixture.agent_becomes(AgentState::Working);
        fixture.agent_becomes(AgentState::Idle);
        let slots = fixture.app.directory_read_slots.clone();
        let _held = slots
            .clone()
            .try_acquire_many_owned(slots.available_permits() as u32)
            .unwrap();

        let error = fixture.result(&task.task_id).unwrap_err();

        assert_eq!(error.error.code, "directory_busy");
    }

    #[tokio::test]
    async fn a_task_cancelled_before_it_was_sent_has_no_result() {
        let mut fixture = fixture(AgentState::Idle);
        fixture.submit("first");
        fixture.agent_becomes(AgentState::Working);
        let queued = fixture.submit("second");
        assert_eq!(queued.state, TaskState::Queued);
        fixture.pane_prints(b"output of the first task\r\n");

        let response = fixture.app.handle_task_cancel(
            "req".into(),
            TaskTarget {
                task_id: queued.task_id.clone(),
            },
        );
        assert!(response.contains("cancelled"), "{response}");

        let error = fixture.result(&queued.task_id).unwrap_err();
        assert_eq!(error.error.code, "task_result_unavailable");
    }

    #[test]
    fn each_remote_task_gets_its_own_unguessable_result_folder() {
        let first = remote_result_dir();
        let second = remote_result_dir();

        assert_ne!(first, second);
        assert!(first.starts_with("/tmp/herdr-task-"), "{first}");
        assert_eq!(first.len(), "/tmp/herdr-task-".len() + 32);
    }

    #[tokio::test]
    async fn each_local_task_gets_its_own_new_result_folder() {
        let mut fixture = fixture(AgentState::Idle);
        let first = fixture.submit_with("one", true);
        fixture.agent_becomes(AgentState::Working);
        fixture.agent_becomes(AgentState::Idle);
        let second = fixture.submit_with("two", true);

        let folder = |task: &TaskInfo| {
            std::path::PathBuf::from(task.result_path.clone().unwrap())
                .parent()
                .unwrap()
                .to_path_buf()
        };
        let (first, second) = (folder(&first), folder(&second));
        let _ = std::fs::remove_dir(&first);
        let _ = std::fs::remove_dir(&second);
        assert_ne!(first, second);
    }
}
