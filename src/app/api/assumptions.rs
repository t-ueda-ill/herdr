//! `agent.assumptions.*`: asks an agent what it decided without its user and
//! sends the user's replies back. The question is a task, so it queues behind
//! work in progress and its answer outlives a restart.

use crate::api::schema::{
    AssumptionsAnswer, AssumptionsAskParams, AssumptionsInfo, AssumptionsReplyParams,
    AssumptionsState, AssumptionsTarget, ResponseResult, TaskPurpose, TaskState, TaskSubmitParams,
};
use crate::app::App;
use crate::tasks::{AskedAgent, OffHostPermit, Task, TaskId, TaskOrigin};
use crate::terminal::TerminalId;

use super::responses::{encode_error, encode_success};

/// What can be read of one question now.
struct Reading {
    state: AssumptionsState,
    items: Vec<crate::api::schema::Assumption>,
    text: Option<String>,
    reason: Option<String>,
}

impl Reading {
    fn of_state(state: AssumptionsState, reason: Option<String>) -> Self {
        Self {
            state,
            items: Vec::new(),
            text: None,
            reason,
        }
    }
}

impl App {
    pub(super) fn handle_assumptions_ask(
        &mut self,
        id: String,
        params: AssumptionsAskParams,
    ) -> String {
        let Some(terminal) = self
            .parse_pane_id(&params.pane_id)
            .and_then(|(ws_idx, pane)| self.state.terminal_id_for_pane(ws_idx, pane))
        else {
            return encode_error(
                id,
                "pane_not_found",
                format!("pane {} not found", params.pane_id),
            );
        };
        // Why refused even from the user's own TUI: herdr copies the answer
        // off the host and keeps it, and nothing of a protected host is kept.
        if self
            .state
            .terminals
            .get(&terminal)
            .is_some_and(super::protected_hosts::terminal_is_protected)
        {
            return encode_error(
                id,
                super::protected_hosts::ERROR_CODE,
                "herdr keeps nothing an agent on a protected host writes; ask it in its pane",
            );
        }
        // Why the running question and not an error: a second press, or a
        // second client, wants the same answer.
        if let Some(running) = self
            .newest_question(&terminal)
            .filter(|task| !task.state.is_finished())
            .map(|task| task.id)
        {
            return self.assumptions_response(id, running);
        }
        let permit = self.off_host_permit(&params.pane_id, params.allow_off_host);
        let asked_agent = self.agent_there(&terminal);
        let submitted = self.submit_task(
            &id,
            TaskSubmitParams {
                target: params.pane_id,
                text: crate::assumptions::QUESTION.into(),
                key: None,
                result_file: true,
                requested_by: None,
            },
            TaskOrigin {
                purpose: Some(TaskPurpose::Assumptions),
                off_host_permit: permit,
                asked_agent,
                ..TaskOrigin::default()
            },
        );
        match submitted {
            Ok(task) => self.assumptions_response(id, task),
            Err(response) => response,
        }
    }

    pub(super) fn handle_assumptions_list(&mut self, id: String) -> String {
        let mut newest = std::collections::HashMap::new();
        for task in self.state.tasks.iter().filter(|task| is_question(task)) {
            newest
                .entry(&task.terminal)
                .and_modify(|kept: &mut &Task| {
                    if kept.id < task.id {
                        *kept = task;
                    }
                })
                .or_insert(task);
        }
        let mut assumptions: Vec<AssumptionsInfo> = newest
            .into_values()
            .filter_map(|task| self.assumptions_answer(task).map(|answer| answer.info))
            .collect();
        assumptions.sort_by(|a, b| a.pane_id.cmp(&b.pane_id));
        encode_success(id, ResponseResult::AssumptionsList { assumptions })
    }

    pub(super) fn handle_assumptions_get(
        &mut self,
        id: String,
        target: AssumptionsTarget,
    ) -> String {
        match self
            .question(&target.task_id)
            .and_then(|task| self.assumptions_answer(task))
        {
            Some(answer) => encode_success(id, ResponseResult::AssumptionsAnswer { answer }),
            None => question_not_found(id, &target.task_id),
        }
    }

    pub(super) fn handle_assumptions_reply(
        &mut self,
        id: String,
        params: AssumptionsReplyParams,
    ) -> String {
        let Some((question, asked_agent, answer)) =
            self.question(&params.task_id).and_then(|task| {
                Some((
                    task.id,
                    self.agent_there(&task.terminal),
                    self.assumptions_answer(task)?,
                ))
            })
        else {
            return question_not_found(id, &params.task_id);
        };
        match answer.info.state {
            AssumptionsState::Ready => {}
            AssumptionsState::Answered => {
                return encode_error(
                    id,
                    "assumptions_answered",
                    format!("{} was answered already", params.task_id),
                );
            }
            _ => {
                return encode_error(
                    id,
                    "assumptions_not_ready",
                    format!("the agent has not answered {}", params.task_id),
                );
            }
        }
        let text = match crate::assumptions::reply_text(&answer.items, &params.replies) {
            Ok(text) => text,
            Err(message) => return encode_error(id, "invalid_params", message),
        };
        let permit = self.off_host_permit(&answer.info.pane_id, params.allow_off_host);
        let sent = self.submit_task(
            &id,
            TaskSubmitParams {
                target: answer.info.pane_id,
                text,
                key: None,
                result_file: false,
                requested_by: None,
            },
            TaskOrigin {
                purpose: Some(TaskPurpose::AssumptionReplies),
                off_host_permit: permit,
                asked_agent,
                ..TaskOrigin::default()
            },
        );
        match sent {
            Ok(reply) => {
                self.state.tasks.set_answered(question, reply);
                self.schedule_task_save();
                self.assumptions_response(id, question)
            }
            Err(response) => response,
        }
    }

    /// What lets a message reach the agent of an ssh or container pane: the
    /// user's yes now, or one they gave for this agent on this connection.
    pub(super) fn off_host_permit(&self, pane: &str, allowed_now: bool) -> Option<OffHostPermit> {
        let (ws_idx, pane_id) = self.parse_pane_id(pane)?;
        let terminal = self.state.terminal_id_for_pane(ws_idx, pane_id)?;
        let permit = OffHostPermit {
            agent: self
                .state
                .terminals
                .get(&terminal)?
                .effective_known_agent()?,
            process: self.lookup_runtime_sender(ws_idx, pane_id)?.child_pid(),
        };
        let location = self.pane_info(ws_idx, pane_id)?.location;
        // Why not a failure sent back: that one has a permission of its own.
        let allowed_before = || {
            self.state.tasks.iter().any(|task| {
                task.terminal == terminal
                    && task.off_host_permit == Some(permit)
                    && task.purpose != Some(TaskPurpose::CheckFailure)
                    && location.as_ref() == Some(&task.location)
            })
        };
        (allowed_now || allowed_before()).then_some(permit)
    }

    /// The agent in the pane and its session; none while herdr sees no agent.
    pub(super) fn agent_there(&self, terminal: &TerminalId) -> Option<AskedAgent> {
        let terminal = self.state.terminals.get(terminal)?;
        let label = terminal.effective_agent_label()?.to_string();
        let session = crate::app::creation::terminal_agent_session_info(terminal)
            .filter(|session| session.agent == label)
            .map(|session| session.value);
        Some(AskedAgent {
            label,
            session,
            exited: false,
        })
    }

    /// Whether the agent that was asked is still the one in the pane. Why yes
    /// while none is seen: a restarted server sees it a moment later.
    pub(super) fn asked_agent_is_there(&self, task: &Task) -> bool {
        match (&task.asked_agent, self.agent_there(&task.terminal)) {
            (Some(asked), Some(there)) => asked.is(&there.label, there.session.as_deref()),
            _ => true,
        }
    }

    fn question(&self, task_id: &str) -> Option<&Task> {
        self.state
            .tasks
            .get(TaskId::parse(task_id)?)
            .filter(|task| is_question(task))
    }

    fn newest_question(&self, terminal: &TerminalId) -> Option<&Task> {
        self.state
            .tasks
            .iter()
            .filter(|task| {
                is_question(task) && task.terminal == *terminal && self.asked_agent_is_there(task)
            })
            .max_by_key(|task| task.id)
    }

    fn assumptions_response(&self, id: String, task: TaskId) -> String {
        match self
            .state
            .tasks
            .get(task)
            .and_then(|task| self.assumptions_answer(task))
        {
            Some(answer) => encode_success(
                id,
                ResponseResult::Assumptions {
                    assumptions: answer.info,
                },
            ),
            None => question_not_found(id, &task.public()),
        }
    }

    /// None once the agent is gone.
    fn assumptions_answer(&self, task: &Task) -> Option<AssumptionsAnswer> {
        let pane_id = self
            .terminal_public_pane_id(&task.terminal)
            .filter(|_| self.asked_agent_is_there(task))?;
        let mut reading = read_question(task);
        // Why: herdr sends nothing to a blocked agent, so the question waits
        // for the user as much as the agent does.
        let blocked = self
            .state
            .terminals
            .get(&task.terminal)
            .is_some_and(|terminal| terminal.state == crate::detect::AgentState::Blocked);
        if blocked && task.state == TaskState::Queued {
            reading.state = AssumptionsState::NeedsInput;
        }
        // Why undone when the message was lost: the agent never saw the
        // replies, and the user has to be able to send them again. Evidence
        // tells it did, even when the task was lost later.
        let replied = task.answered_by.is_some_and(|reply| {
            self.state.tasks.get(reply).is_none_or(|reply| {
                reply.evidence.is_some()
                    || !matches!(
                        reply.state,
                        TaskState::Lost | TaskState::Stalled | TaskState::Cancelled
                    )
            })
        });
        if replied && reading.state == AssumptionsState::Ready {
            reading.state = AssumptionsState::Answered;
        }
        Some(AssumptionsAnswer {
            info: AssumptionsInfo {
                task_id: task.id.public(),
                pane_id,
                state: reading.state,
                count: reading.items.len(),
                reason: reading.reason,
            },
            items: reading.items,
            text: reading.text,
        })
    }
}

/// Why not a cancelled one: the user took the question back before it was sent.
fn is_question(task: &Task) -> bool {
    task.purpose == Some(TaskPurpose::Assumptions) && task.state != TaskState::Cancelled
}

fn read_question(task: &Task) -> Reading {
    match task.state {
        TaskState::NeedsInput => return Reading::of_state(AssumptionsState::NeedsInput, None),
        TaskState::Completed => {}
        state if state.is_finished() => {
            return Reading::of_state(AssumptionsState::Failed, task.reason.clone())
        }
        _ => return Reading::of_state(AssumptionsState::Asking, None),
    }
    let (written, items) = match &task.saved_result {
        Some(saved) => (Some(&saved.text), crate::assumptions::parse(&saved.text)),
        None if !task.capture_settled => {
            return Reading::of_state(AssumptionsState::Asking, None);
        }
        // Why the screen only when it holds items: anything else on it is in
        // the pane already, and is not an answer.
        None => (
            None,
            task.screen_tail
                .as_deref()
                .zip(task.result_path.as_deref())
                .and_then(|(screen, path)| crate::assumptions::after(screen, path))
                .map(crate::assumptions::parse)
                .unwrap_or_default(),
        ),
    };
    let written = written
        .map(|text| text.trim())
        .filter(|text| !text.is_empty());
    if items.is_empty() && written.is_none() {
        return Reading::of_state(
            AssumptionsState::Failed,
            Some("the agent wrote no answer".into()),
        );
    }
    Reading {
        state: AssumptionsState::Ready,
        text: written.filter(|_| items.is_empty()).map(str::to_string),
        items,
        reason: None,
    }
}

fn question_not_found(id: String, task_id: &str) -> String {
    encode_error(
        id,
        "assumptions_not_found",
        format!("{task_id} is not a question about assumptions"),
    )
}

#[cfg(test)]
mod tests;
