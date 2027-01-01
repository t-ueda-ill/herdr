//! The sessions Claude Code and Codex keep in their own files, read where
//! Herdr has panes, and what the user marked about them.
//!
//! Everything a place prints is data of that place: another machine's text
//! never reaches a shell or the screen unchecked.

pub(crate) mod marks;
pub(crate) mod rows;

use serde_json::Value;

use crate::api::schema::AgentSessionState;

/// Runs as `sh -c READ_SCRIPT sh <days> [session id...]`.
pub(crate) const READ_SCRIPT: &str = include_str!("agent_sessions/read.sh");
/// Claude Code deletes older sessions by default.
pub(crate) const DAYS: &str = "30";
/// Codex does not tell which sessions have a process, so another Codex on the
/// same machine hides that one went away. After this long it did.
const CODEX_QUIET_MS: u64 = 12 * 60 * 60 * 1000;
/// A longer silence can be a Codex that went away while another one runs.
const CODEX_BUSY_MS: u64 = 10 * 60 * 1000;
/// Of one place, the last active ones.
const MAX_SESSIONS: usize = 500;
const MAX_TEXT_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum SessionAgent {
    Claude,
    Codex,
}

impl SessionAgent {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub(crate) fn parse(label: &str) -> Option<Self> {
        match label {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }
}

/// One session as its place told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Session {
    pub(crate) agent: SessionAgent,
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) last_active_ms: u64,
    pub(crate) state: AgentSessionState,
    /// Whether a process has it open. `None` where nothing tells.
    pub(crate) running: Option<bool>,
    /// Claude's short id of a background session, for `claude attach`.
    pub(crate) background: Option<String>,
    pub(crate) cwd: Option<String>,
    /// Where it can be resumed: Claude looks only where it started.
    pub(crate) start_cwd: Option<String>,
    pub(crate) branch: Option<String>,
    pub(crate) pr_url: Option<String>,
    pub(crate) last_prompt: Option<String>,
    pub(crate) web_url: Option<String>,
}

impl Session {
    /// The command that goes on with it, as typed into a shell where it is.
    pub(crate) fn command(&self) -> Option<Vec<String>> {
        if let Some(background) = &self.background {
            return Some(vec!["claude".into(), "attach".into(), background.clone()]);
        }
        let source = format!("herdr:{}", self.agent.label());
        let session = crate::agent_resume::AgentSessionRef::id(self.id.clone())?;
        crate::agent_resume::plan(&source, self.agent.label(), &session).map(|plan| plan.argv)
    }
}

/// How the last turn in a record stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// The user or a tool spoke last, or a tool was called.
    Open,
    Answered,
    Interrupted,
    Error,
    Unknown,
}

impl Turn {
    fn parse(word: &str) -> Self {
        match word {
            "asked" | "tool" => Self::Open,
            "answered" => Self::Answered,
            "interrupted" => Self::Interrupted,
            "error" => Self::Error,
            _ => Self::Unknown,
        }
    }

    /// The state when nothing is known to work on it.
    fn at_rest(self) -> AgentSessionState {
        match self {
            Self::Interrupted => AgentSessionState::Interrupted,
            Self::Error => AgentSessionState::Failed,
            Self::Open | Self::Answered | Self::Unknown => AgentSessionState::Ended,
        }
    }
}

/// What `claude agents --json` says about a session.
struct ListedAgent {
    session_id: String,
    background: Option<String>,
    name: Option<String>,
    running: bool,
    status: Option<String>,
    state: Option<String>,
}

fn listed_agents(json: &str) -> Option<Vec<ListedAgent>> {
    let Value::Array(agents) = serde_json::from_str(json).ok()? else {
        return None;
    };
    let text = |agent: &Value, key: &str| agent.get(key)?.as_str().map(str::to_owned);
    Some(
        agents
            .iter()
            .filter_map(|agent| {
                Some(ListedAgent {
                    session_id: text(agent, "sessionId")?,
                    background: text(agent, "id").filter(|id| is_plain_id(id)),
                    name: text(agent, "name"),
                    running: agent.get("pid").is_some_and(Value::is_number),
                    status: text(agent, "status"),
                    state: text(agent, "state"),
                })
            })
            .collect(),
    )
}

/// Ids are typed into shells and put into links.
pub(crate) fn is_plain_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// The string after `"key":` in a piece of JSON that may be cut off.
fn json_text(piece: &str, key: &str) -> Option<String> {
    let marker = format!("\"{key}\":\"");
    let rest = &piece[piece.find(&marker)? + marker.len()..];
    let mut end = rest.len();
    let mut escaped = false;
    for (at, byte) in rest.bytes().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => {
                end = at;
                break;
            }
            _ => {}
        }
    }
    let mut text = &rest[..end];
    if end == rest.len() {
        // The script cuts by bytes, and half a character came as this.
        text = text.trim_end_matches(char::REPLACEMENT_CHARACTER);
    }
    // A cut can fall inside an escape; at most `\ud83d\ude0` is left of it.
    for _ in 0..12 {
        if let Ok(text) = serde_json::from_str::<String>(&format!("\"{text}\"")) {
            return Some(text);
        }
        let (last, _) = text.char_indices().next_back()?;
        text = &text[..last];
    }
    None
}

/// One line of it, without what only a terminal understands.
fn shown(text: &str) -> Option<String> {
    let words: Vec<_> = text
        .split(|ch: char| ch.is_whitespace() || ch.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let text: String = words.join(" ").chars().take(MAX_TEXT_CHARS).collect();
    (!text.is_empty()).then_some(text)
}

fn shown_field(piece: &str, key: &str) -> Option<String> {
    json_text(piece, key).as_deref().and_then(shown)
}

/// Kept as it is: a path with odd bytes is left out, not changed.
fn path_field(piece: &str) -> Option<String> {
    json_text(piece, "cwd").filter(|path| !path.is_empty() && !path.chars().any(char::is_control))
}

fn time_field(piece: &str) -> Option<u64> {
    let text = json_text(piece, "timestamp")?;
    let time =
        time::OffsetDateTime::parse(&text, &time::format_description::well_known::Rfc3339).ok()?;
    u64::try_from(time.unix_timestamp_nanos() / 1_000_000).ok()
}

/// What is known of one record file while its lines come in.
struct Record {
    agent: SessionAgent,
    id: String,
    title: Option<String>,
    custom_title: Option<String>,
    prompt: Option<String>,
    pr_url: Option<String>,
    web_url: Option<String>,
    turn: Turn,
    at: Option<u64>,
    cwd: Option<String>,
    start_cwd: Option<String>,
    branch: Option<String>,
    /// A program started it, and nobody goes back to it.
    by_program: bool,
}

impl Record {
    fn new(agent: SessionAgent, id: &str) -> Option<Self> {
        is_plain_id(id).then(|| Self {
            agent,
            id: id.to_owned(),
            title: None,
            custom_title: None,
            prompt: None,
            pr_url: None,
            web_url: None,
            turn: Turn::Unknown,
            at: None,
            cwd: None,
            start_cwd: None,
            branch: None,
            by_program: false,
        })
    }

    fn take(&mut self, tag: &str, value: &str) {
        match tag {
            "title" => self.title = shown_field(value, "aiTitle"),
            "custom-title" => self.custom_title = shown_field(value, "customTitle"),
            "prompt" => self.prompt = shown_field(value, "lastPrompt"),
            "pr" => {
                self.pr_url = shown_field(value, "prUrl")
                    .filter(|url| crate::app::actions::safe_web_url(url).is_some());
            }
            "web" => {
                self.web_url = json_text(value, "bridgeSessionId")
                    .filter(|id| is_plain_id(id))
                    .map(|id| format!("https://claude.ai/code/{id}"));
            }
            "meta" => {
                // Why with the quote: `session_id` holds the same text.
                match json_text(value, "id").filter(|id| is_plain_id(id)) {
                    Some(id) => self.id = id,
                    None => self.by_program = true,
                }
                self.cwd = path_field(value);
                self.branch = shown_field(value, "branch");
            }
            "start" => self.start_cwd = path_field(value),
            "turn" => {
                let (turn, rest) = value.split_once(' ').unwrap_or((value, ""));
                self.turn = Turn::parse(turn);
                self.at = time_field(rest);
                if self.agent == SessionAgent::Claude {
                    self.cwd = path_field(rest);
                    // Claude writes `HEAD` outside a branch.
                    self.branch = shown_field(rest, "gitBranch").filter(|name| name != "HEAD");
                    self.by_program =
                        json_text(rest, "entrypoint").is_some_and(|entry| entry.starts_with("sdk"));
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Default)]
struct CodexTexts {
    first: Option<String>,
    last: Option<String>,
    name: Option<String>,
}

/// Reads what [`READ_SCRIPT`] printed. `None` when it did not get to its end.
/// The sessions in `asked` are kept however many others are newer.
pub(crate) fn parse(output: &str, asked: &[String], now_ms: u64) -> Option<Vec<Session>> {
    let mut agents = None;
    let mut codex_running = false;
    let mut records: Vec<Record> = Vec::new();
    // Why apart: a file with an unusable name must not fill the one before.
    let mut in_record = false;
    let mut texts: std::collections::HashMap<String, CodexTexts> = Default::default();
    let mut ended = false;
    for line in output.lines() {
        let (tag, value) = line.split_once(' ').unwrap_or((line, ""));
        match tag {
            "end" => ended = true,
            "claude-agents" => agents = listed_agents(value),
            "codex-running" => codex_running = true,
            "claude-file" | "codex-file" => {
                let name = value.rsplit('/').next().unwrap_or_default();
                let name = name.strip_suffix(".jsonl").unwrap_or(name);
                let (agent, id) = if tag == "claude-file" {
                    (SessionAgent::Claude, name)
                } else {
                    // Its `meta` line names it.
                    (SessionAgent::Codex, "codex")
                };
                let record = Record::new(agent, id);
                in_record = record.is_some();
                records.extend(record);
            }
            "codex-first" | "codex-last" | "codex-name" => {
                let key = if tag == "codex-name" {
                    "id"
                } else {
                    "session_id"
                };
                let Some(id) = json_text(value, key) else {
                    continue;
                };
                let texts = texts.entry(id).or_default();
                match tag {
                    "codex-first" => texts.first = shown_field(value, "text"),
                    "codex-last" => texts.last = shown_field(value, "text"),
                    _ => texts.name = shown_field(value, "thread_name"),
                }
            }
            _ if in_record => {
                if let Some(record) = records.last_mut() {
                    record.take(tag, value);
                }
            }
            _ => {}
        }
    }
    if !ended {
        return None;
    }
    let mut sessions: Vec<Session> = records
        .into_iter()
        .filter(|record| !record.by_program)
        .filter_map(|record| match record.agent {
            SessionAgent::Claude => claude_session(record, agents.as_deref()),
            SessionAgent::Codex => {
                let texts = texts.get(&record.id).cloned().unwrap_or_default();
                codex_session(record, texts, codex_running, now_ms)
            }
        })
        .collect();
    sessions.sort_by(|a, b| {
        b.last_active_ms
            .cmp(&a.last_active_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    // A resumed Codex session can have more than one file.
    let mut seen = std::collections::HashSet::new();
    sessions.retain(|session| seen.insert((session.agent, session.id.clone())));
    let mut count = 0;
    sessions.retain(|session| {
        count += 1;
        count <= MAX_SESSIONS || asked.contains(&session.id)
    });
    Some(sessions)
}

fn claude_session(record: Record, agents: Option<&[ListedAgent]>) -> Option<Session> {
    let listed = agents
        .unwrap_or_default()
        .iter()
        .find(|agent| agent.session_id == record.id);
    let state = match listed {
        Some(agent) if agent.running => match agent.status.as_deref() {
            Some("busy") => AgentSessionState::Working,
            Some("waiting") => AgentSessionState::Waiting,
            _ => record.turn.at_rest(),
        },
        Some(agent) => match agent.state.as_deref() {
            Some("working") => AgentSessionState::Working,
            Some("blocked") => AgentSessionState::Waiting,
            Some("failed") => AgentSessionState::Failed,
            _ => record.turn.at_rest(),
        },
        // Why only with a list: without one, a session at work in another
        // terminal looks the same.
        None if agents.is_some() && record.turn == Turn::Open => AgentSessionState::Lost,
        None => record.turn.at_rest(),
    };
    let title = record
        .custom_title
        .or(record.title)
        .or_else(|| listed.and_then(|agent| agent.name.as_deref().and_then(shown)))
        .or_else(|| record.prompt.clone())?;
    Some(Session {
        agent: SessionAgent::Claude,
        id: record.id,
        title,
        last_active_ms: record.at?,
        state,
        running: agents.map(|_| listed.is_some_and(|agent| agent.running)),
        background: listed.and_then(|agent| agent.background.clone()),
        start_cwd: record.start_cwd.or_else(|| record.cwd.clone()),
        cwd: record.cwd,
        branch: record.branch,
        pr_url: record.pr_url,
        last_prompt: record.prompt,
        web_url: record.web_url,
    })
}

fn codex_session(
    record: Record,
    texts: CodexTexts,
    codex_running: bool,
    now_ms: u64,
) -> Option<Session> {
    // Ask AI started it.
    if texts.first.as_deref().is_some_and(|first| {
        first.starts_with("Read ") && first.contains("It holds what the herdr pane ")
    }) {
        return None;
    }
    let last_active_ms = record.at?;
    let quiet_ms = now_ms.saturating_sub(last_active_ms);
    let (state, running) = match record.turn {
        Turn::Open if !codex_running => (AgentSessionState::Lost, Some(false)),
        Turn::Open if quiet_ms >= CODEX_QUIET_MS => (AgentSessionState::Lost, None),
        Turn::Open => (
            AgentSessionState::Working,
            (quiet_ms < CODEX_BUSY_MS).then_some(true),
        ),
        // One of the Codex that run can have it open.
        turn => (turn.at_rest(), (!codex_running).then_some(false)),
    };
    Some(Session {
        agent: SessionAgent::Codex,
        id: record.id,
        title: texts.name.or(texts.first).or_else(|| texts.last.clone())?,
        last_active_ms,
        state,
        running,
        background: None,
        start_cwd: record.start_cwd.or_else(|| record.cwd.clone()),
        cwd: record.cwd,
        branch: record.branch,
        pr_url: None,
        last_prompt: texts.last,
        web_url: None,
    })
}

#[cfg(test)]
mod tests;
