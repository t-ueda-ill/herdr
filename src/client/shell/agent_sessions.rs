//! The agent sessions of every place the active server has open: the last
//! active first, those that stopped half way, and the favorites.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};

use super::endpoint_queries::EndpointQueryKind;
use super::*;
use crate::api::schema::{
    AgentSessionAvailability, AgentSessionFailure, AgentSessionListParams, AgentSessionMarkParams,
    AgentSessionOpenParams, AgentSessionRow, AgentSessionState, Method, ResponseResult,
};

const LIST_METHOD: &str = "agent.sessions.list";
/// While places still answer.
const READING_INTERVAL: Duration = Duration::from_millis(400);
const REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const PAGE: isize = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SessionFilter {
    #[default]
    All,
    Stopped,
    Favorites,
}

impl SessionFilter {
    const ORDER: [Self; 3] = [Self::All, Self::Stopped, Self::Favorites];

    fn next(self, forward: bool) -> Self {
        let at = Self::ORDER.iter().position(|it| *it == self).unwrap_or(0);
        let step = if forward { 1 } else { Self::ORDER.len() - 1 };
        Self::ORDER[(at + step) % Self::ORDER.len()]
    }

    pub(super) fn takes(self, row: &AgentSessionRow) -> bool {
        match self {
            Self::All => true,
            Self::Stopped => is_stopped(row),
            Self::Favorites => row.favorite,
        }
    }
}

/// It stopped half way, and the user still wants to see that.
pub(super) fn is_stopped(row: &AgentSessionRow) -> bool {
    row.state.is_stopped() && !row.dismissed
}

pub(super) fn stop_reason(state: AgentSessionState) -> &'static str {
    match state {
        AgentSessionState::Waiting => "waiting for your answer",
        AgentSessionState::Failed => "ended with an error",
        AgentSessionState::Interrupted => "interrupted",
        AgentSessionState::Lost => "gone in the middle of its work",
        _ => "",
    }
}

/// `owner/repo/pull/41` as `PR #41`, and any other address as it is.
pub(super) fn pr_label(url: &str) -> String {
    match url.trim_end_matches('/').rsplit_once("/pull/") {
        Some((_, number)) if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) => {
            format!("PR #{number}")
        }
        _ => url.to_owned(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SessionId {
    agent: String,
    id: String,
    location: String,
}

impl SessionId {
    fn of(row: &AgentSessionRow) -> Self {
        Self {
            agent: row.agent.clone(),
            id: row.session_id.clone(),
            location: row.location.clone(),
        }
    }

    fn is(&self, row: &AgentSessionRow) -> bool {
        self.agent == row.agent && self.id == row.session_id && self.location == row.location
    }
}

#[derive(Debug)]
pub(super) struct ClientAgentSessionsOverlay {
    /// Tells this opening from others: an answer to a screen that was closed
    /// must not change the next one.
    screen: u64,
    pub(super) rows: Vec<AgentSessionRow>,
    pub(super) failures: Vec<AgentSessionFailure>,
    /// Places still answer.
    pub(super) reading: bool,
    ask_at: Instant,
    pub(super) filter: SessionFilter,
    pub(super) query: TextEditor,
    pub(super) search_focused: bool,
    selected: Option<SessionId>,
    pub(super) opening: bool,
    pub(super) error: Option<String>,
    /// `error` is about the list, so the next list ends it.
    list_failed: bool,
}

/// A row that is listed now.
pub(super) struct ListedSession<'a> {
    pub(super) row: &'a AgentSessionRow,
    /// Shown below it: why it stopped, or the field the search found.
    pub(super) note: Option<String>,
}

/// The fields beside the title that are searched, in the order they are shown.
fn searched(row: &AgentSessionRow) -> [Option<String>; 6] {
    [
        row.branch.clone(),
        row.pr_url.as_deref().map(pr_label),
        row.cwd.clone(),
        row.last_prompt.clone(),
        row.pr_url.clone(),
        Some(format!("{} {}", row.agent, row.location)),
    ]
}

impl ClientAgentSessionsOverlay {
    /// The rows of the filter and the search, in the order of the server.
    pub(super) fn listed(&self) -> Vec<ListedSession<'_>> {
        let words: Vec<String> = self
            .query
            .as_str()
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.rows
            .iter()
            .filter(|row| self.filter.takes(row))
            .filter_map(|row| {
                let note = match (self.filter, row.availability) {
                    (_, AgentSessionAvailability::Gone) => Some("its record is gone".to_owned()),
                    (SessionFilter::Stopped, _) => Some(stop_reason(row.state).to_owned()),
                    _ => None,
                };
                let title = row.title.to_lowercase();
                let missing: Vec<_> = words.iter().filter(|word| !title.contains(*word)).collect();
                if missing.is_empty() {
                    return Some(ListedSession { row, note });
                }
                let fields: Vec<(String, String)> = searched(row)
                    .into_iter()
                    .flatten()
                    .map(|field| (field.to_lowercase(), field))
                    .collect();
                let holds = |word: &String| fields.iter().any(|(lower, _)| lower.contains(word));
                if !missing.iter().all(|word| holds(word)) {
                    return None;
                }
                let found = fields
                    .into_iter()
                    .find(|(lower, _)| missing.iter().any(|word| lower.contains(*word)));
                Some(ListedSession {
                    row,
                    note: found.map(|(_, field)| field).or(note),
                })
            })
            .collect()
    }

    pub(super) fn count(&self, filter: SessionFilter) -> usize {
        self.rows.iter().filter(|row| filter.takes(row)).count()
    }

    /// Where the selection is in `listed`; the first row without one.
    pub(super) fn selected_at(&self, listed: &[ListedSession<'_>]) -> usize {
        self.selected
            .as_ref()
            .and_then(|id| listed.iter().position(|it| id.is(it.row)))
            .unwrap_or(0)
    }

    pub(super) fn selected_row(&self) -> Option<&AgentSessionRow> {
        let listed = self.listed();
        listed.get(self.selected_at(&listed)).map(|it| it.row)
    }

    fn select(&mut self, at: usize) {
        self.selected = self.listed().get(at).map(|it| SessionId::of(it.row));
    }

    /// Selects the row that took the place of one that left the list.
    fn follow_selection(&mut self, at: usize) {
        let listed = self.listed();
        let listed_still = |id: &SessionId| listed.iter().any(|it| id.is(it.row));
        if self.selected.as_ref().is_some_and(|id| !listed_still(id)) {
            let last = listed.len().saturating_sub(1);
            self.select(at.min(last));
        }
    }

    fn move_by(&mut self, delta: isize) {
        let listed = self.listed();
        let last = listed.len().saturating_sub(1);
        let at = self.selected_at(&listed);
        self.select(at.saturating_add_signed(delta).min(last));
    }

    fn set_filter(&mut self, filter: SessionFilter) {
        self.filter = filter;
        self.selected = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentSessionsButton {
    Filter(SessionFilterHit),
    Search,
    Open,
    Favorite,
    Dismiss,
    Web,
    Close,
    /// A row by its place in the list.
    Row(usize),
    /// The star of a row.
    Star(usize),
}

/// [`SessionFilter`] as the hit map holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SessionFilterHit(pub(super) SessionFilter);

impl ClientShellState {
    pub(super) fn open_agent_sessions(&mut self, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        let active = self.active_endpoint_id.clone();
        if !self.endpoint_advertises(&active, LIST_METHOD) {
            // Its notice tells that this server cannot.
            self.push_endpoint_method(
                Method::AgentSessionsList(AgentSessionListParams { at_once: true }),
                outcome,
            );
            return;
        }
        let now = Instant::now();
        self.overlay = Some(ClientShellOverlay::AgentSessions(Box::new(
            ClientAgentSessionsOverlay {
                // Asking takes a number, so the next opening has another.
                screen: self.next_request_id,
                rows: Vec::new(),
                failures: Vec::new(),
                reading: true,
                ask_at: now,
                filter: SessionFilter::default(),
                query: TextEditor::default(),
                search_focused: false,
                selected: None,
                opening: false,
                error: None,
                list_failed: false,
            },
        )));
        self.sync_agent_sessions(now, outcome);
    }

    fn sessions_screen(&mut self, screen: u64) -> Option<&mut ClientAgentSessionsOverlay> {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::AgentSessions(overlay)) if overlay.screen == screen => {
                Some(overlay)
            }
            _ => None,
        }
    }

    /// Asks again while the screen is open. Runs on the timer.
    pub(crate) fn sync_agent_sessions(&mut self, now: Instant, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::AgentSessions(overlay)) = self.overlay.as_ref() else {
            return;
        };
        // Why not while it opens one: the answer would wait behind it.
        if now < overlay.ask_at || overlay.opening {
            return;
        }
        let screen = overlay.screen;
        let endpoint_id = self.active_endpoint_id.clone();
        let asked = self.query_endpoint(
            &endpoint_id,
            Method::AgentSessionsList(AgentSessionListParams { at_once: true }),
            EndpointQueryKind::AgentSessions { screen },
            outcome,
        );
        if let Some(overlay) = self.sessions_screen(screen).filter(|_| asked) {
            overlay.ask_at = now + REFRESH_INTERVAL;
        }
    }

    pub(super) fn receive_agent_sessions(
        &mut self,
        endpoint_id: &ClientEndpointId,
        screen: u64,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> bool {
        if *endpoint_id != self.active_endpoint_id {
            return false;
        }
        let Some(overlay) = self.sessions_screen(screen) else {
            return false;
        };
        match result {
            Ok(ResponseResult::AgentSessions {
                sessions,
                failures,
                reading,
            }) => {
                // Why kept: a row can move, and Enter must open the one that
                // was looked at.
                if overlay.selected.is_none() && !overlay.rows.is_empty() {
                    let at = overlay.selected_row().map(SessionId::of);
                    overlay.selected = at;
                }
                let at = overlay.selected_at(&overlay.listed());
                overlay.rows = sessions;
                overlay.failures = failures;
                overlay.follow_selection(at);
                if std::mem::take(&mut overlay.list_failed) {
                    overlay.error = None;
                }
                overlay.reading = reading;
                if reading {
                    overlay.ask_at = Instant::now() + READING_INTERVAL;
                }
            }
            Ok(_) => {}
            Err(error) => {
                overlay.reading = false;
                overlay.error = Some(error.message);
                overlay.list_failed = true;
            }
        }
        true
    }

    /// Marks a row, on the screen at once.
    fn mark_agent_session(
        &mut self,
        change: impl FnOnce(&mut AgentSessionRow) -> (Option<bool>, Option<bool>),
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::AgentSessions(overlay)) = self.overlay.as_mut() else {
            return;
        };
        let Some(id) = overlay.selected_row().map(SessionId::of) else {
            return;
        };
        let listed = overlay.listed();
        let at = overlay.selected_at(&listed);
        let Some(row) = overlay.rows.iter_mut().find(|row| id.is(row)) else {
            return;
        };
        let before = row.clone();
        let (favorite, dismissed) = change(row);
        overlay.error = None;
        overlay.list_failed = false;
        overlay.selected = Some(id.clone());
        overlay.follow_selection(at);
        let screen = overlay.screen;
        let sent = self.push_endpoint_method_with_kind(
            Method::AgentSessionsMark(AgentSessionMarkParams {
                agent: id.agent.clone(),
                session_id: id.id.clone(),
                location: id.location.clone(),
                favorite,
                dismissed,
            }),
            PendingEndpointKind::AgentSessionMark { screen },
            outcome,
        );
        if let Some(overlay) = self.sessions_screen(screen).filter(|_| !sent) {
            // No answer will come that takes it back.
            if let Some(row) = overlay.rows.iter_mut().find(|row| id.is(row)) {
                *row = before;
            }
            overlay.selected = Some(id);
        }
    }

    fn press_agent_sessions_button(
        &mut self,
        button: AgentSessionsButton,
        outcome: &mut ClientShellInput,
    ) {
        use AgentSessionsButton as B;
        let Some(ClientShellOverlay::AgentSessions(overlay)) = self.overlay.as_mut() else {
            return;
        };
        if overlay.opening && button != B::Close {
            return;
        }
        match button {
            B::Close => self.overlay = None,
            B::Search => overlay.search_focused = true,
            B::Filter(SessionFilterHit(filter)) => overlay.set_filter(filter),
            B::Star(at) => {
                overlay.select(at);
                self.press_agent_sessions_button(B::Favorite, outcome);
            }
            B::Row(at) => {
                overlay.select(at);
                self.press_agent_sessions_button(B::Open, outcome);
            }
            B::Favorite => self.mark_agent_session(
                |row| {
                    row.favorite = !row.favorite;
                    (Some(row.favorite), None)
                },
                outcome,
            ),
            B::Dismiss => {
                if overlay
                    .selected_row()
                    .is_some_and(|row| row.state.is_stopped())
                {
                    self.mark_agent_session(
                        |row| {
                            row.dismissed = !row.dismissed;
                            (None, Some(row.dismissed))
                        },
                        outcome,
                    );
                }
            }
            B::Web => {
                let url = overlay.selected_row().and_then(|row| row.web_url.clone());
                if let Some(url) =
                    url.filter(|url| crate::app::actions::safe_web_url(url).is_some())
                {
                    outcome.actions.push(ClientShellAction::OpenSafeWebUrl(url));
                }
            }
            B::Open => {
                let Some(id) = overlay.selected_row().map(SessionId::of) else {
                    return;
                };
                overlay.error = None;
                overlay.list_failed = false;
                let screen = overlay.screen;
                let sent = self.push_endpoint_method_with_kind(
                    Method::AgentSessionsOpen(AgentSessionOpenParams {
                        agent: id.agent,
                        session_id: id.id,
                        location: id.location,
                        focus: true,
                    }),
                    PendingEndpointKind::AgentSessionOpen { screen },
                    outcome,
                );
                if let Some(overlay) = self.sessions_screen(screen) {
                    overlay.opening = sent;
                }
            }
        }
    }

    pub(super) fn handle_agent_sessions_endpoint_result(
        &mut self,
        kind: PendingEndpointKind,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) {
        let (PendingEndpointKind::AgentSessionMark { screen }
        | PendingEndpointKind::AgentSessionOpen { screen }) = kind
        else {
            return;
        };
        let Some(overlay) = self.sessions_screen(screen) else {
            return;
        };
        let opened = matches!(kind, PendingEndpointKind::AgentSessionOpen { .. });
        // Why not for a mark: one that was sent before can answer meanwhile.
        if opened {
            overlay.opening = false;
        }
        match result {
            Ok(_) if opened => self.overlay = None,
            Ok(_) => {}
            Err(error) => {
                overlay.error = Some(error.message);
                overlay.list_failed = false;
                // What was marked on the screen did not happen.
                overlay.ask_at = Instant::now();
            }
        }
    }

    pub(super) fn insert_agent_sessions_text(&mut self, text: &str) -> bool {
        let Some(ClientShellOverlay::AgentSessions(overlay)) = self.overlay.as_mut() else {
            return false;
        };
        if overlay.search_focused && overlay.query.insert(text) {
            overlay.selected = None;
        }
        true
    }

    pub(super) fn route_agent_sessions_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        use AgentSessionsButton as B;
        let Some(ClientShellOverlay::AgentSessions(overlay)) = self.overlay.as_mut() else {
            return false;
        };
        if key.kind == KeyEventKind::Release {
            return true;
        }
        outcome.repaint = true;
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        if overlay.search_focused && code == KeyCode::Esc {
            overlay.search_focused = false;
            return true;
        }
        match (code, modifiers) {
            (KeyCode::Up, _) | (KeyCode::Char('p'), KeyModifiers::CONTROL) => overlay.move_by(-1),
            (KeyCode::Down, _) | (KeyCode::Char('n'), KeyModifiers::CONTROL) => overlay.move_by(1),
            (KeyCode::PageUp, _) => overlay.move_by(-PAGE),
            (KeyCode::PageDown, _) => overlay.move_by(PAGE),
            (KeyCode::Tab, _) => overlay.set_filter(overlay.filter.next(true)),
            (KeyCode::BackTab, _) => overlay.set_filter(overlay.filter.next(false)),
            (KeyCode::Enter, _) if key.kind == KeyEventKind::Press => {
                self.press_agent_sessions_button(B::Open, outcome);
            }
            (KeyCode::Enter, _) => {}
            _ if overlay.search_focused => {
                if overlay.query.handle_key(key) == Some(true) {
                    overlay.selected = None;
                }
            }
            (KeyCode::Esc, _) => self.press_agent_sessions_button(B::Close, outcome),
            (KeyCode::Home, _) => overlay.select(0),
            (KeyCode::End, _) => overlay.move_by(isize::MAX),
            // Why the typed character: on some layouts `/` needs Shift.
            _ if crate::input::keybind_help_text_char(key) == Some('/') => {
                self.press_agent_sessions_button(B::Search, outcome);
            }
            (KeyCode::Char('k'), KeyModifiers::NONE) => overlay.move_by(-1),
            (KeyCode::Char('j'), KeyModifiers::NONE) => overlay.move_by(1),
            (KeyCode::Char('f'), KeyModifiers::NONE) => {
                self.press_agent_sessions_button(B::Favorite, outcome);
            }
            (KeyCode::Char('x'), KeyModifiers::NONE) => {
                self.press_agent_sessions_button(B::Dismiss, outcome);
            }
            (KeyCode::Char('o'), KeyModifiers::NONE) => {
                self.press_agent_sessions_button(B::Web, outcome);
            }
            _ => {}
        }
        true
    }

    pub(super) fn route_agent_sessions_mouse(
        &mut self,
        kind: MouseEventKind,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(ClientShellOverlay::AgentSessions(overlay)) = self.overlay.as_mut() else {
            return false;
        };
        match kind {
            MouseEventKind::ScrollUp => overlay.move_by(-1),
            MouseEventKind::ScrollDown => overlay.move_by(1),
            MouseEventKind::Down(MouseButton::Left) => {
                let hit = self
                    .hits
                    .agent_sessions_buttons
                    .iter()
                    .find(|(rect, _)| super::contains(*rect, point))
                    .map(|(_, button)| *button);
                let Some(button) = hit else {
                    return true;
                };
                self.press_agent_sessions_button(button, outcome);
            }
            _ => return true,
        }
        outcome.repaint = true;
        true
    }
}
