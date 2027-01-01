//! Puts what places told, what the user marked and what panes show now into
//! one list.

use std::collections::{BTreeMap, BTreeSet};

use crate::api::schema::{
    AgentSessionAvailability, AgentSessionRow, AgentSessionState, AgentStatus,
};

use super::marks::{Marks, SessionKey};
use super::{Session, SessionAgent};

/// What was read last, by location.
pub(crate) type Places = BTreeMap<String, Vec<Session>>;

/// A session a pane shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LiveSession {
    pub(crate) pane_id: String,
    pub(crate) status: AgentStatus,
}

pub(crate) struct Listing<'a> {
    pub(crate) places: &'a Places,
    /// The locations that answered last time.
    pub(crate) read: &'a BTreeSet<String>,
    pub(crate) marks: &'a Marks,
    pub(crate) live: &'a BTreeMap<SessionKey, LiveSession>,
}

/// A pane knows better than a record whether its agent works.
fn state_now(recorded: AgentSessionState, live: Option<&LiveSession>) -> AgentSessionState {
    match live.map(|live| live.status) {
        Some(AgentStatus::Working) => AgentSessionState::Working,
        Some(AgentStatus::Blocked) => AgentSessionState::Waiting,
        Some(AgentStatus::Idle | AgentStatus::Done) => match recorded {
            AgentSessionState::Interrupted | AgentSessionState::Failed => recorded,
            _ => AgentSessionState::Ended,
        },
        Some(AgentStatus::Unknown) if recorded == AgentSessionState::Lost => {
            AgentSessionState::Ended
        }
        Some(AgentStatus::Unknown) | None => recorded,
    }
}

impl Listing<'_> {
    /// The last active first.
    pub(crate) fn rows(&self) -> Vec<AgentSessionRow> {
        let mut rows = Vec::new();
        let mut listed = BTreeSet::new();
        for (location, sessions) in self.places {
            for session in sessions {
                let key = SessionKey {
                    location: location.clone(),
                    agent: session.agent,
                    id: session.id.clone(),
                };
                let mark = self.marks.get(&key);
                let live = self.live.get(&key);
                rows.push(AgentSessionRow {
                    agent: session.agent.label().to_owned(),
                    session_id: session.id.clone(),
                    location: location.clone(),
                    title: session.title.clone(),
                    last_active_at: session.last_active_ms,
                    state: state_now(session.state, live),
                    dismissed: mark
                        .and_then(|mark| mark.dismissed_at)
                        .is_some_and(|at| at >= session.last_active_ms),
                    favorite: mark.is_some_and(|mark| mark.favorite),
                    availability: self.availability(location),
                    pane_id: live.map(|live| live.pane_id.clone()),
                    cwd: session.cwd.clone(),
                    branch: session.branch.clone(),
                    pr_url: session.pr_url.clone(),
                    last_prompt: session.last_prompt.clone(),
                    web_url: session.web_url.clone(),
                });
                listed.insert(key);
            }
        }
        for (key, mark) in self.marks {
            if !mark.favorite || listed.contains(key) {
                continue;
            }
            let live = self.live.get(key);
            rows.push(AgentSessionRow {
                agent: key.agent.label().to_owned(),
                session_id: key.id.clone(),
                location: key.location.clone(),
                title: mark.title.clone(),
                last_active_at: mark.last_active_ms,
                state: state_now(AgentSessionState::Ended, live),
                dismissed: false,
                favorite: true,
                availability: match self.availability(&key.location) {
                    AgentSessionAvailability::Available if live.is_none() => {
                        AgentSessionAvailability::Gone
                    }
                    availability => availability,
                },
                pane_id: live.map(|live| live.pane_id.clone()),
                cwd: None,
                branch: None,
                pr_url: None,
                last_prompt: None,
                web_url: None,
            });
        }
        rows.sort_by(|a, b| {
            b.last_active_at
                .cmp(&a.last_active_at)
                .then_with(|| a.location.cmp(&b.location))
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        rows
    }

    fn availability(&self, location: &str) -> AgentSessionAvailability {
        if self.read.contains(location) {
            AgentSessionAvailability::Available
        } else {
            AgentSessionAvailability::Disconnected
        }
    }
}

/// What one place answered.
#[derive(Debug)]
pub(crate) struct PlaceRead {
    pub(crate) location: String,
    pub(crate) result: Result<Vec<Session>, String>,
}

/// The id Claude or Codex gave the session, when Herdr knows both.
pub(crate) fn key_of(location: &str, agent: &str, id: &str) -> Option<SessionKey> {
    Some(SessionKey {
        location: location.to_owned(),
        agent: SessionAgent::parse(agent)?,
        id: super::is_plain_id(id).then(|| id.to_owned())?,
    })
}
