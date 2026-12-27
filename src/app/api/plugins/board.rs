//! The view `herdr.board`: the agents and the tasks sent to them, sorted
//! into columns by state. The server makes it from its own state and
//! answers it as a plugin view, so every client draws it with no plugin
//! installed.

use std::collections::{HashMap, HashSet};

use crate::api::schema::{
    AgentInfo, AgentStatus, PaneStanding, PluginCommandLogInfo, PluginCommandStatus,
    PluginViewBadge, PluginViewColumn, PluginViewContent, PluginViewItem, PluginViewTone,
    TaskState, VerifyStanding, VerifyState,
};
use crate::tasks::Task;

pub(in crate::app::api) const BOARD_VIEW: &str = crate::screen_layout::model::SERVER_BOARD_VIEW;
pub(super) const BOARD_TITLE: &str = "Agent board";
/// The column a waiting task is dropped on to cancel it.
pub(super) const STALLED: &str = "stalled";
const FINISHED_TASKS_SHOWN: usize = 10;
/// Why cut: a prompt's first line can be a whole pasted document, and a
/// card shows only its start.
const LABEL_MAX_CHARS: usize = 200;

/// What a card stands for, told from its id.
pub(in crate::app::api) enum Card<'a> {
    Task(&'a str),
    Pane(&'a str),
}

pub(in crate::app::api) fn card(id: &str) -> Card<'_> {
    if crate::tasks::TaskId::parse(id).is_some() {
        Card::Task(id)
    } else {
        Card::Pane(id)
    }
}

/// The server's facts the board shows.
pub(super) struct BoardFacts<'a> {
    pub(super) agents: &'a [AgentInfo],
    pub(super) tasks: &'a [&'a Task],
    /// Workspace names by workspace id.
    pub(super) spaces: &'a HashMap<String, String>,
    /// How the work of each agent stands against the checks, by pane id.
    pub(super) standings: &'a HashMap<String, PaneStanding>,
    pub(super) home: Option<&'a str>,
    pub(super) now_ms: u64,
}

pub(super) fn board(facts: &BoardFacts<'_>) -> PluginViewContent {
    // Why once: the tasks kept can be hundreds, and looking each one's
    // agent up in the panes would walk them all every read.
    let by_terminal: HashMap<&str, &AgentInfo> = facts
        .agents
        .iter()
        .map(|agent| (agent.terminal_id.as_str(), agent))
        .collect();
    let task_card =
        |task: &Task| facts.task_card(task, by_terminal.get(task.terminal.as_str()).copied());
    // Why only these: a task in them is what its agent does now. A queued
    // task is not sent yet and a stalled one was never taken, so the agent
    // keeps its own card for what it really does.
    let on_a_task: HashSet<&str> = facts
        .tasks
        .iter()
        .filter(|task| {
            matches!(
                task.state,
                TaskState::Submitted | TaskState::Running | TaskState::NeedsInput
            )
        })
        .map(|task| task.terminal.as_str())
        .collect();
    let own_cards = || {
        facts
            .agents
            .iter()
            .filter(|agent| !on_a_task.contains(agent.terminal_id.as_str()))
    };
    let agents = |status: AgentStatus| {
        own_cards()
            .filter(move |agent| agent.agent_status == status)
            .filter(|agent| facts.checks_need_you(agent).is_none())
            .map(|agent| facts.agent_card(agent))
    };
    let checks = own_cards().filter_map(|agent| {
        Some(PluginViewItem {
            footer: Some(facts.checks_need_you(agent)?),
            ..facts.agent_card(agent)
        })
    });
    let tasks = |states: &'static [TaskState]| {
        facts
            .tasks
            .iter()
            .filter(|task| states.contains(&task.state))
            .map(|task| task_card(task))
    };
    // Why a submitted task runs: it is in the pane already, and no drop can
    // take it back.
    let waiting: Vec<_> = tasks(&[TaskState::Queued]).collect();
    let stalled: Vec<_> = tasks(&[TaskState::Stalled, TaskState::Lost]).collect();
    let mut finished: Vec<&Task> = facts
        .tasks
        .iter()
        .copied()
        .filter(|task| task.state == TaskState::Completed)
        .collect();
    finished.sort_by_key(|task| std::cmp::Reverse(task.finished_at_ms));
    let finished = finished
        .into_iter()
        .take(FINISHED_TASKS_SHOWN)
        .map(task_card);

    let mut columns = vec![
        column(
            "needs",
            "Needs you",
            PluginViewTone::Bad,
            agents(AgentStatus::Blocked)
                .chain(checks)
                .chain(tasks(&[TaskState::NeedsInput]))
                .collect(),
        ),
        column(
            "done",
            "Answered",
            PluginViewTone::Ok,
            agents(AgentStatus::Done).collect(),
        ),
    ];
    // Why both only with tasks: nobody who types into the panes directly
    // ever fills them.
    let cancels = !waiting.is_empty();
    if !waiting.is_empty() {
        columns.push(column("queued", "Waiting", PluginViewTone::Dim, waiting));
    }
    columns.push(column(
        "running",
        "Running",
        PluginViewTone::Warn,
        agents(AgentStatus::Working)
            .chain(tasks(&[TaskState::Submitted, TaskState::Running]))
            .collect(),
    ));
    // Why also while tasks wait: dropping one on it cancels the task.
    if cancels || !stalled.is_empty() {
        columns.push(column(STALLED, "Stalled", PluginViewTone::Bad, stalled));
    }
    columns.push(PluginViewColumn {
        empty: Some("nothing finished yet".into()),
        ..column(
            "finished",
            "Finished",
            PluginViewTone::Dim,
            agents(AgentStatus::Idle).chain(finished).collect(),
        )
    });
    PluginViewContent::Board { columns }
}

fn column(
    id: &str,
    title: &str,
    tone: PluginViewTone,
    items: Vec<PluginViewItem>,
) -> PluginViewColumn {
    PluginViewColumn {
        id: id.into(),
        title: title.into(),
        tone: Some(tone),
        items,
        ..PluginViewColumn::default()
    }
}

impl BoardFacts<'_> {
    /// Why a stopped agent waits for the user on account of its checks.
    fn checks_need_you(&self, agent: &AgentInfo) -> Option<String> {
        if !matches!(agent.agent_status, AgentStatus::Done | AgentStatus::Idle) {
            return None;
        }
        let found = self.standings.get(&agent.pane_id)?;
        match found.state {
            VerifyState::Waiting => Some("checks wait for you".into()),
            // Why not once it is sent back: the agent has to act then.
            _ if found.standing != VerifyStanding::Current || found.sent_back.is_some() => None,
            _ => found.failed.clone(),
        }
    }

    fn space(&self, workspace_id: &str) -> PluginViewBadge {
        PluginViewBadge {
            text: self
                .spaces
                .get(workspace_id)
                .map_or(workspace_id, String::as_str)
                .to_string(),
            tone: None,
        }
    }

    fn agent_card(&self, agent: &AgentInfo) -> PluginViewItem {
        PluginViewItem {
            id: agent.pane_id.clone(),
            label: agent
                .display_agent
                .as_ref()
                .or(agent.agent.as_ref())
                .or(agent.name.as_ref())
                .cloned()
                .unwrap_or_else(|| "agent".into()),
            badges: vec![self.space(&agent.workspace_id)],
            detail: agent
                .foreground_cwd
                .as_deref()
                .or(agent.cwd.as_deref())
                .map(|folder| self.under_home(folder)),
            ..PluginViewItem::default()
        }
    }

    fn task_card(&self, task: &Task, agent: Option<&AgentInfo>) -> PluginViewItem {
        let at = task
            .finished_at_ms
            .or(task.submitted_at_ms)
            .unwrap_or(task.created_at_ms);
        PluginViewItem {
            id: task.id.public(),
            label: task
                .text
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(LABEL_MAX_CHARS)
                .collect(),
            detail: task.reason.clone(),
            badges: vec![agent.map_or_else(
                || PluginViewBadge {
                    text: task.target.clone(),
                    tone: None,
                },
                |agent| self.space(&agent.workspace_id),
            )],
            footer: Some(format!("{} · {}", task.target, self.ago(at))),
            tone: Some(match task.state {
                TaskState::NeedsInput | TaskState::Stalled => PluginViewTone::Bad,
                TaskState::Running => PluginViewTone::Warn,
                TaskState::Completed => PluginViewTone::Ok,
                _ => PluginViewTone::Dim,
            }),
            ..PluginViewItem::default()
        }
    }

    fn under_home(&self, folder: &str) -> String {
        self.home
            .filter(|home| !home.is_empty())
            .and_then(|home| folder.strip_prefix(home))
            .filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
            .map_or_else(|| folder.to_string(), |rest| format!("~{rest}"))
    }

    fn ago(&self, at_ms: u64) -> String {
        match self.now_ms.saturating_sub(at_ms) / 60_000 {
            0 => "now".into(),
            minutes @ 1..=59 => format!("{minutes}m"),
            minutes => format!("{}h", minutes / 60),
        }
    }
}

/// What a choice answers with. Why a log that ran nothing: the answer of
/// `plugin.view.select` is a command's log, and the server did the work.
pub(super) fn chosen(action: &str, now_ms: u64) -> PluginCommandLogInfo {
    PluginCommandLogInfo {
        log_id: BOARD_VIEW.into(),
        plugin_id: "herdr".into(),
        action_id: Some(action.into()),
        event: None,
        command: Vec::new(),
        status: PluginCommandStatus::Succeeded,
        started_unix_ms: now_ms,
        finished_unix_ms: Some(now_ms),
        exit_code: None,
        stdout: None,
        stderr: None,
        error: None,
    }
}
