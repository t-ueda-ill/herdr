//! What an agent decided without its user: the mark beside each agent that
//! asks it, and the screen that takes the user's replies.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crossterm::event::{KeyEventKind, MouseButton, MouseEventKind};

use super::endpoint_queries::EndpointQueryKind;
use super::layout_views::{ViewHit, ViewTarget};
use super::*;
use crate::api::schema::{
    Assumption, AssumptionReply, AssumptionVerdict, AssumptionsAnswer, AssumptionsAskParams,
    AssumptionsInfo, AssumptionsReplyParams, AssumptionsState, AssumptionsTarget, EmptyParams,
    Method, PaneTarget, ResponseResult,
};

pub(super) const CHECK_LABEL: &str = "Check assumptions";
const ASK_METHOD: &str = "agent.assumptions.ask";
const LIST_METHOD: &str = "agent.assumptions.list";
pub(super) const OFF_HOST_CODE: &str = "agent_off_host_undeclared";
/// Every mark is this wide, so a row does not move when its mark changes.
const MARK_WIDTH: u16 = 3;
/// A mark and the blank cell before it.
pub(super) const MARK_ROOM: u16 = MARK_WIDTH + 1;
/// Why not on narrower rows, such as the collapsed sidebar's: the mark would
/// hide which agent it belongs to.
const MIN_ROW_WIDTH: u16 = 12;
/// How often to look again while an agent works on its answer.
pub(super) const WAIT_INTERVAL: Duration = Duration::from_secs(1);
/// How often to look when nothing is awaited. Why at all: another client's
/// question or reply can leave every agent's state as it was.
const IDLE_INTERVAL: Duration = Duration::from_secs(10);

/// Why with the items: task ids repeat across servers and sessions, and a
/// reply must not land on another question's item.
#[derive(Debug)]
struct Draft {
    items: Vec<Assumption>,
    replies: Vec<Option<AssumptionReply>>,
}

/// When something about the agents was listed last, and what they did then.
#[derive(Debug, Default)]
pub(super) struct AgentListing {
    at: Option<Instant>,
    agents: Vec<(String, crate::api::schema::AgentStatus)>,
    /// When what the agents do was last found different.
    changed_at: Option<Instant>,
}

impl AgentListing {
    pub(super) fn agents(
        snapshot: &ClientShellSnapshot,
    ) -> Vec<(String, crate::api::schema::AgentStatus)> {
        snapshot
            .agents
            .iter()
            .map(|agent| (agent.pane_id.clone(), agent.agent_status))
            .collect()
    }

    pub(super) fn is_due(
        &self,
        now: Instant,
        agents: &[(String, crate::api::schema::AgentStatus)],
        waits: bool,
    ) -> bool {
        let Some(at) = self.at else {
            return true;
        };
        let interval = if waits { WAIT_INTERVAL } else { IDLE_INTERVAL };
        self.agents != agents || !agents.is_empty() && now.saturating_duration_since(at) >= interval
    }

    pub(super) fn listed(
        &mut self,
        now: Instant,
        agents: Vec<(String, crate::api::schema::AgentStatus)>,
    ) {
        if self.agents != agents {
            self.changed_at = Some(now);
        }
        self.at = Some(now);
        self.agents = agents;
    }

    pub(super) fn changed_within(&self, now: Instant, span: Duration) -> bool {
        self.changed_at
            .is_some_and(|at| now.saturating_duration_since(at) < span)
    }

    /// Lists again at the next chance.
    pub(super) fn forget(&mut self) {
        self.at = None;
    }
}

/// Marks and the panes of their agents.
pub(super) type MarkHits = Vec<(Rect, String)>;

/// The questions of the active server.
#[derive(Debug, Default)]
pub(super) struct AssumptionMarks {
    by_pane: HashMap<String, AssumptionsInfo>,
    /// Replies the user has not sent, by task, so closing the screen to look
    /// at the agent, or another server, does not lose them.
    drafts: HashMap<(ClientEndpointId, String), Draft>,
    listing: AgentListing,
    /// Where the marks are drawn.
    pub(super) hits: Vec<(Rect, String)>,
}

#[derive(Debug)]
pub(super) struct ClientAssumptionsOverlay {
    pub(super) pane_id: String,
    /// The agent as its row names it.
    pub(super) agent: String,
    pub(super) page: AssumptionsPage,
    /// A request of this screen waits for its answer.
    pub(super) sending: bool,
    pub(super) error: Option<String>,
    pub(super) scroll: usize,
}

#[derive(Debug)]
pub(super) enum AssumptionsPage {
    Items(AssumptionItems),
    /// What the agent wrote in no form herdr can read.
    Text(String),
    Failed(String),
    /// The agent runs over ssh or in a container; the user allows it once.
    AllowOffHost {
        /// The reply to send again once allowed; none for the question.
        reply: Option<(String, Vec<AssumptionReply>)>,
    },
}

#[derive(Debug)]
pub(super) struct AssumptionItems {
    pub(super) task_id: String,
    pub(super) items: Vec<Assumption>,
    pub(super) replies: Vec<Option<AssumptionReply>>,
    pub(super) at: usize,
    /// The reply in the user's own words, while they type it.
    pub(super) editor: Option<TextEditor>,
}

impl AssumptionItems {
    pub(super) fn complete(&self) -> bool {
        self.replies.iter().all(Option::is_some)
    }

    fn step(&mut self, delta: isize) {
        let last = self.items.len().saturating_sub(1) as isize;
        self.at = (self.at as isize + delta).clamp(0, last) as usize;
    }

    /// Keeps the reply and shows the next item without one.
    fn reply(&mut self, reply: AssumptionReply) {
        if let Some(slot) = self.replies.get_mut(self.at) {
            *slot = Some(reply);
        }
        let count = self.replies.len();
        if let Some(next) = (1..count)
            .map(|ahead| (self.at + ahead) % count)
            .find(|index| self.replies[*index].is_none())
        {
            self.at = next;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AssumptionsButton {
    Right,
    Wrong,
    Words,
    Previous,
    Next,
    /// Sends the replies, allows the agent, or keeps the typed reply.
    Go,
    AskAgain,
    Close,
}

/// The mark of an agent with `info` as its newest question.
fn mark(info: Option<&AssumptionsInfo>, palette: &Palette) -> (String, Style) {
    let dim = Style::default().fg(palette.overlay0);
    match info.map(|info| (info.state, info.count)) {
        Some((AssumptionsState::Asking | AssumptionsState::NeedsInput, _)) => ("[…]".into(), dim),
        Some((AssumptionsState::Ready, count)) => {
            let count = match count {
                0..=9 => count.to_string(),
                _ => "+".into(),
            };
            (
                format!("[{count}]"),
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            )
        }
        Some((AssumptionsState::Failed, _)) => ("[!]".into(), Style::default().fg(palette.red)),
        _ => ("[?]".into(), dim),
    }
}

/// The agent a board card stands for; none for a task's card.
fn card_agent(id: &str) -> Option<&str> {
    let is_task = id
        .strip_prefix("t_")
        .is_some_and(|number| number.parse::<u64>().is_ok());
    (!is_task).then_some(id)
}

/// The cells one-row cards leave for the marks of their agents.
#[derive(Debug, Clone, Default)]
pub(super) struct MarkRoom {
    /// For the mark every agent of a server that asks has.
    cells: u16,
    /// Agents that have the mark of their checks too.
    checked: HashSet<String>,
}

impl MarkRoom {
    pub(super) fn of_card(&self, id: &str) -> u16 {
        match card_agent(id) {
            Some(pane) if self.checked.contains(pane) => self.cells + MARK_ROOM,
            Some(_) => self.cells,
            None => 0,
        }
    }
}

impl ClientShellState {
    pub(super) fn offers_assumptions(&self, pane_id: &str) -> bool {
        self.endpoint_advertises_method(ASK_METHOD)
            && !self.assist_links.iter().any(|link| link.pane_id == pane_id)
            && self
                .snapshot
                .as_deref()
                .is_some_and(|snapshot| snapshot.agents.iter().any(|it| it.pane_id == pane_id))
    }

    /// Every pane `offers_assumptions` holds for, for drawing many at once.
    fn assumption_agents(&self) -> HashSet<&str> {
        let assists = self
            .assist_links
            .iter()
            .map(|link| link.pane_id.as_str())
            .collect::<HashSet<_>>();
        self.snapshot
            .iter()
            .flat_map(|snapshot| &snapshot.agents)
            .map(|agent| agent.pane_id.as_str())
            .filter(|pane| !assists.contains(pane))
            .collect()
    }

    /// The cells the mark that asks an agent takes.
    fn asks_room(&self) -> u16 {
        if self.endpoint_advertises_method(ASK_METHOD) {
            MARK_ROOM
        } else {
            0
        }
    }

    /// The room the board's one-row cards leave for marks.
    pub(super) fn reserve_board_marks(&mut self) {
        let room = MarkRoom {
            cells: self.asks_room(),
            checked: self.check_marks.by_pane.keys().cloned().collect(),
        };
        self.layout_view_uis
            .entry(crate::screen_layout::model::SERVER_BOARD_VIEW.into())
            .or_default()
            .mark_room = room;
    }

    /// Draws a mark on every agent row and agent card that was just drawn.
    /// Why from the places a click lands: every list and board records them,
    /// so a new one gets its marks without knowing them.
    /// Returns where they are, and where those of the checks are.
    pub(super) fn draw_agent_marks(
        &self,
        buffer: &mut Buffer,
        overlay_only: bool,
    ) -> (MarkHits, MarkHits) {
        // With the width of the row or card each is on.
        let mut placed: Vec<(Rect, String, u16)> = Vec::new();
        let asks_room = self.asks_room();
        if asks_room > 0 || !self.check_marks.by_pane.is_empty() {
            let agents = self.assumption_agents();
            if !overlay_only {
                let rows = self
                    .hits
                    .agents
                    .iter()
                    .map(|(rect, pane)| (*rect, pane))
                    .chain(
                        self.hits
                            .endpoint_agents
                            .iter()
                            .filter(|(_, endpoint, _)| *endpoint == self.active_endpoint_id)
                            .map(|(rect, _, pane)| (*rect, pane)),
                    );
                for (rect, pane) in rows {
                    if rect.width >= MIN_ROW_WIDTH && agents.contains(pane.as_str()) {
                        let x = rect.right() - MARK_ROOM;
                        let mark = Rect::new(x, rect.y, MARK_ROOM, 1);
                        placed.push((mark, pane.clone(), rect.width));
                    }
                }
            }
            for hit in &self.layout_view_hits {
                if let Some((rect, pane)) = card_mark(hit) {
                    if agents.contains(pane) {
                        placed.push((rect, pane.to_string(), hit.rect.width));
                    }
                }
            }
        }
        let checks = self.draw_check_marks(buffer, &placed, asks_room);
        if asks_room == 0 {
            return (MarkHits::new(), checks);
        }
        for (rect, pane, _) in &placed {
            let (text, style) = mark(self.assumptions.by_pane.get(pane), &self.config.palette);
            let blank = rect.width - MARK_WIDTH;
            super::render::put_text(
                buffer,
                rect.x,
                rect.y,
                rect.width,
                &format!("{:blank$}{text}", "", blank = usize::from(blank)),
                style,
            );
        }
        let asks = placed
            .into_iter()
            .map(|(rect, pane, _)| (rect, pane))
            .collect();
        (asks, checks)
    }

    pub(super) fn reset_assumptions(&mut self) {
        self.assumptions = AssumptionMarks {
            drafts: std::mem::take(&mut self.assumptions.drafts),
            ..AssumptionMarks::default()
        };
    }

    /// Lists the questions again when something may have changed. Runs on the
    /// timer.
    pub(crate) fn sync_assumptions(&mut self, now: Instant, outcome: &mut ClientShellInput) {
        let endpoint_id = self.active_endpoint_id.clone();
        if !self.endpoint_advertises(&endpoint_id, LIST_METHOD) {
            return;
        }
        let Some(agents) = self.snapshot.as_deref().map(AgentListing::agents) else {
            return;
        };
        let waits = self.assumptions.by_pane.values().any(|info| {
            matches!(
                info.state,
                AssumptionsState::Asking | AssumptionsState::NeedsInput
            )
        });
        if self.assumptions.listing.is_due(now, &agents, waits)
            && self.query_endpoint(
                &endpoint_id,
                Method::AssumptionsList(EmptyParams::default()),
                EndpointQueryKind::Assumptions,
                outcome,
            )
        {
            self.assumptions.listing.listed(now, agents);
        }
    }

    pub(super) fn receive_assumptions(
        &mut self,
        endpoint_id: &ClientEndpointId,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> bool {
        let Ok(ResponseResult::AssumptionsList { assumptions }) = result else {
            return false;
        };
        if *endpoint_id != self.active_endpoint_id {
            return false;
        }
        let by_pane: HashMap<_, _> = assumptions
            .into_iter()
            .map(|info| (info.pane_id.clone(), info))
            .collect();
        let changed = by_pane != self.assumptions.by_pane;
        self.assumptions.drafts.retain(|(endpoint, task), _| {
            endpoint != endpoint_id || by_pane.values().any(|info| info.task_id == *task)
        });
        self.assumptions.by_pane = by_pane;
        changed
    }

    /// Asks the agent of `pane_id`, or shows what it answered.
    pub(super) fn check_assumptions(&mut self, pane_id: String, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        let known = self.assumptions.by_pane.get(&pane_id).cloned();
        match known.map(|info| (info.state, info)) {
            Some((AssumptionsState::Asking, _)) => {}
            Some((AssumptionsState::NeedsInput, _)) => {
                self.push_endpoint_method(Method::PaneFocus(PaneTarget { pane_id }), outcome);
            }
            Some((AssumptionsState::Ready, info)) => {
                self.push_endpoint_method_with_kind(
                    Method::AssumptionsGet(AssumptionsTarget {
                        task_id: info.task_id,
                    }),
                    PendingEndpointKind::AssumptionsGet,
                    outcome,
                );
            }
            Some((AssumptionsState::Failed, info)) => {
                let reason = info.reason.unwrap_or_else(|| "no answer".into());
                self.show_assumptions(pane_id, AssumptionsPage::Failed(reason));
            }
            _ => {
                self.ask_assumptions(pane_id, false, outcome);
            }
        }
    }

    pub(super) fn check_focused_assumptions(&mut self, outcome: &mut ClientShellInput) {
        let focused = self
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.focused_pane_id.clone());
        if let Some(pane_id) = focused.filter(|pane| self.offers_assumptions(pane)) {
            self.check_assumptions(pane_id, outcome);
        }
    }

    /// The agent as its row names it.
    pub(super) fn agent_title(&self, pane_id: &str) -> String {
        self.snapshot
            .as_deref()
            .and_then(|snapshot| {
                let agent = snapshot.agents.iter().find(|it| it.pane_id == pane_id)?;
                agent
                    .display_agent
                    .clone()
                    .or_else(|| agent.name.clone())
                    .or_else(|| agent.agent.clone())
            })
            .unwrap_or_else(|| "agent".into())
    }

    /// Whether something is drawn over the marks at `point`.
    pub(super) fn marks_are_covered(&self, point: (u16, u16)) -> bool {
        super::contains(self.hits.notification_toast, point)
            || self.investigation().is_some_and(|tab| tab.dialog.is_some())
    }

    fn show_assumptions(&mut self, pane_id: String, page: AssumptionsPage) {
        let agent = self.agent_title(&pane_id);
        self.overlay = Some(ClientShellOverlay::Assumptions(ClientAssumptionsOverlay {
            pane_id,
            agent,
            page,
            sending: false,
            error: None,
            scroll: 0,
        }));
    }

    fn ask_assumptions(
        &mut self,
        pane_id: String,
        allow_off_host: bool,
        outcome: &mut ClientShellInput,
    ) -> bool {
        self.push_endpoint_method_with_kind(
            Method::AssumptionsAsk(AssumptionsAskParams {
                pane_id: pane_id.clone(),
                allow_off_host,
            }),
            PendingEndpointKind::AssumptionsAsk { pane_id },
            outcome,
        )
    }

    fn send_assumption_replies(
        &mut self,
        pane_id: String,
        task_id: String,
        replies: Vec<AssumptionReply>,
        allow_off_host: bool,
        outcome: &mut ClientShellInput,
    ) -> bool {
        self.push_endpoint_method_with_kind(
            Method::AssumptionsReply(AssumptionsReplyParams {
                task_id: task_id.clone(),
                replies: replies.clone(),
                allow_off_host,
            }),
            PendingEndpointKind::AssumptionsReply {
                pane_id,
                task_id,
                replies,
            },
            outcome,
        )
    }

    pub(super) fn handle_assumptions_endpoint_result(
        &mut self,
        kind: PendingEndpointKind,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) {
        let asked = match &kind {
            PendingEndpointKind::AssumptionsAsk { pane_id }
            | PendingEndpointKind::AssumptionsReply { pane_id, .. } => Some(pane_id.as_str()),
            _ => None,
        };
        // Why: another dialog the user opened meanwhile, also this screen for
        // another agent, must stay as it is.
        let mut own_screen = false;
        if let Some(ClientShellOverlay::Assumptions(overlay)) = self.overlay.as_mut() {
            own_screen = asked == Some(overlay.pane_id.as_str());
            if own_screen {
                overlay.sending = false;
                overlay.error = result.as_ref().err().map(|error| error.message.clone());
            }
        }
        let free = own_screen || self.overlay.is_none();
        let off_host = matches!(
            &result,
            Err(error) if error.code.as_deref() == Some(OFF_HOST_CODE)
        );
        match (kind, result) {
            (PendingEndpointKind::AssumptionsAsk { pane_id }, Err(_)) if off_host && free => {
                self.show_assumptions(pane_id, AssumptionsPage::AllowOffHost { reply: None });
            }
            (
                PendingEndpointKind::AssumptionsReply {
                    pane_id,
                    task_id,
                    replies,
                },
                Err(_),
            ) if off_host && free => self.show_assumptions(
                pane_id,
                AssumptionsPage::AllowOffHost {
                    reply: Some((task_id, replies)),
                },
            ),
            (
                PendingEndpointKind::AssumptionsAsk { .. }
                | PendingEndpointKind::AssumptionsReply { .. },
                Ok(ResponseResult::Assumptions { assumptions }),
            ) => {
                if assumptions.state == AssumptionsState::Answered {
                    self.assumptions
                        .drafts
                        .remove(&(self.active_endpoint_id.clone(), assumptions.task_id.clone()));
                }
                self.assumptions
                    .by_pane
                    .insert(assumptions.pane_id.clone(), assumptions);
                if own_screen {
                    self.overlay = None;
                }
            }
            (
                PendingEndpointKind::AssumptionsGet,
                Ok(ResponseResult::AssumptionsAnswer { answer }),
            ) if self.overlay.is_none() => self.show_answer(answer),
            _ => {}
        }
    }

    pub(super) fn show_answer(&mut self, answer: AssumptionsAnswer) {
        let AssumptionsAnswer { info, items, text } = answer;
        self.assumptions
            .by_pane
            .insert(info.pane_id.clone(), info.clone());
        // Why: another client replied since the last listing.
        if info.state != AssumptionsState::Ready {
            return;
        }
        let page = if items.is_empty() {
            AssumptionsPage::Text(text.unwrap_or_default())
        } else {
            let replies = self
                .assumptions
                .drafts
                .get(&(self.active_endpoint_id.clone(), info.task_id.clone()))
                .filter(|draft| draft.items == items)
                .map(|draft| draft.replies.clone())
                .unwrap_or_else(|| vec![None; items.len()]);
            AssumptionsPage::Items(AssumptionItems {
                task_id: info.task_id,
                at: replies.iter().position(Option::is_none).unwrap_or(0),
                items,
                replies,
                editor: None,
            })
        };
        self.show_assumptions(info.pane_id, page);
    }

    fn press_assumptions_button(
        &mut self,
        button: AssumptionsButton,
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        let Some(ClientShellOverlay::Assumptions(overlay)) = self.overlay.as_mut() else {
            return;
        };
        if button == AssumptionsButton::Close {
            if let AssumptionsPage::Items(items) = &mut overlay.page {
                if items.editor.take().is_some() {
                    return;
                }
            }
            self.overlay = None;
            return;
        }
        // Why closing still works: a server that does not answer must not
        // hold the screen.
        if overlay.sending {
            return;
        }
        overlay.error = None;
        let pane_id = overlay.pane_id.clone();
        match (&mut overlay.page, button) {
            (AssumptionsPage::Items(items), AssumptionsButton::Go) => {
                if let Some(editor) = items.editor.take() {
                    let text = editor.as_str().trim().to_string();
                    if !text.is_empty() {
                        items.reply(AssumptionReply {
                            verdict: None,
                            text: Some(text),
                        });
                    }
                } else if items.complete() {
                    let task_id = items.task_id.clone();
                    let replies = items.replies.iter().flatten().cloned().collect();
                    let sent =
                        self.send_assumption_replies(pane_id, task_id, replies, false, outcome);
                    self.set_assumptions_sending(sent);
                    return;
                }
            }
            (
                AssumptionsPage::Items(items),
                AssumptionsButton::Right | AssumptionsButton::Wrong,
            ) => {
                let verdict = if button == AssumptionsButton::Right {
                    AssumptionVerdict::Right
                } else {
                    AssumptionVerdict::Wrong
                };
                items.reply(AssumptionReply {
                    verdict: Some(verdict),
                    text: None,
                });
            }
            (AssumptionsPage::Items(items), AssumptionsButton::Words) => {
                let typed = items
                    .replies
                    .get(items.at)
                    .and_then(|reply| reply.as_ref()?.text.clone())
                    .unwrap_or_default();
                items.editor = Some(TextEditor::new(&typed, false));
            }
            (AssumptionsPage::Items(items), AssumptionsButton::Previous) => items.step(-1),
            (AssumptionsPage::Items(items), AssumptionsButton::Next) => items.step(1),
            (AssumptionsPage::AllowOffHost { reply }, AssumptionsButton::Go) => {
                let sent = match reply.clone() {
                    Some((task_id, replies)) => {
                        self.send_assumption_replies(pane_id, task_id, replies, true, outcome)
                    }
                    None => self.ask_assumptions(pane_id, true, outcome),
                };
                self.set_assumptions_sending(sent);
                return;
            }
            // Why not `r` here: it would replace the replies that wait to be
            // allowed with a new question.
            (AssumptionsPage::AllowOffHost { .. }, _) => return,
            (_, AssumptionsButton::AskAgain | AssumptionsButton::Go) => {
                let sent = self.ask_assumptions(pane_id, false, outcome);
                self.set_assumptions_sending(sent);
                return;
            }
            _ => return,
        }
        overlay.scroll = 0;
        if let AssumptionsPage::Items(items) = &overlay.page {
            self.assumptions.drafts.insert(
                (self.active_endpoint_id.clone(), items.task_id.clone()),
                Draft {
                    items: items.items.clone(),
                    replies: items.replies.clone(),
                },
            );
        }
    }

    fn set_assumptions_sending(&mut self, sending: bool) {
        if let Some(ClientShellOverlay::Assumptions(overlay)) = self.overlay.as_mut() {
            overlay.sending = sending;
        }
    }

    fn scroll_assumptions(&mut self, delta: isize) {
        let most = self.hits.assumptions_max_scroll;
        if let Some(ClientShellOverlay::Assumptions(overlay)) = self.overlay.as_mut() {
            overlay.scroll = overlay.scroll.saturating_add_signed(delta).min(most);
        }
    }

    pub(super) fn insert_assumptions_text(&mut self, text: &str) -> bool {
        let Some(ClientShellOverlay::Assumptions(overlay)) = self.overlay.as_mut() else {
            return false;
        };
        if let AssumptionsPage::Items(AssumptionItems {
            editor: Some(editor),
            ..
        }) = &mut overlay.page
        {
            editor.insert(text);
        }
        true
    }

    pub(super) fn route_assumptions_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(ClientShellOverlay::Assumptions(overlay)) = self.overlay.as_mut() else {
            return false;
        };
        if key.kind == KeyEventKind::Release {
            return true;
        }
        outcome.repaint = true;
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        if let AssumptionsPage::Items(AssumptionItems {
            editor: Some(editor),
            ..
        }) = &mut overlay.page
        {
            match code {
                KeyCode::Enter => self.press_assumptions_button(AssumptionsButton::Go, outcome),
                KeyCode::Esc => self.press_assumptions_button(AssumptionsButton::Close, outcome),
                _ => {
                    editor.handle_key(key);
                }
            }
            return true;
        }
        if !modifiers.is_empty() {
            return true;
        }
        let button = match code {
            KeyCode::Esc => AssumptionsButton::Close,
            KeyCode::Enter => AssumptionsButton::Go,
            KeyCode::Char('y') => AssumptionsButton::Right,
            KeyCode::Char('n') => AssumptionsButton::Wrong,
            KeyCode::Char('e') => AssumptionsButton::Words,
            KeyCode::Char('r') => AssumptionsButton::AskAgain,
            KeyCode::Left | KeyCode::Up | KeyCode::Char('h' | 'k') => AssumptionsButton::Previous,
            KeyCode::Right | KeyCode::Down | KeyCode::Char('l' | 'j') => AssumptionsButton::Next,
            KeyCode::PageUp | KeyCode::PageDown => {
                self.scroll_assumptions(if code == KeyCode::PageUp { -5 } else { 5 });
                return true;
            }
            _ => return true,
        };
        self.press_assumptions_button(button, outcome);
        true
    }

    /// A press on a mark, or anywhere while the screen is open.
    pub(super) fn route_assumptions_mouse(
        &mut self,
        kind: MouseEventKind,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        match self.overlay.as_ref() {
            Some(ClientShellOverlay::Assumptions(_)) => {}
            None if kind == MouseEventKind::Down(MouseButton::Left)
                && !self.marks_are_covered(point) =>
            {
                let pane = self
                    .assumptions
                    .hits
                    .iter()
                    .find(|(rect, _)| super::contains(*rect, point))
                    .map(|(_, pane)| pane.clone());
                let Some(pane) = pane else {
                    return false;
                };
                self.check_assumptions(pane, outcome);
                return true;
            }
            _ => return false,
        }
        match kind {
            MouseEventKind::ScrollUp => self.scroll_assumptions(-1),
            MouseEventKind::ScrollDown => self.scroll_assumptions(1),
            MouseEventKind::Down(MouseButton::Left) => {
                let button = self
                    .hits
                    .assumptions_buttons
                    .iter()
                    .find(|(rect, _)| super::contains(*rect, point))
                    .map(|(_, button)| *button);
                if let Some(button) = button {
                    self.press_assumptions_button(button, outcome);
                }
            }
            _ => return true,
        }
        outcome.repaint = true;
        true
    }
}

/// Where the mark of a board card goes: over the end of a box's top line, or
/// in the room a one-row card leaves.
fn card_mark(hit: &ViewHit) -> Option<(Rect, &str)> {
    if hit.view != crate::screen_layout::model::SERVER_BOARD_VIEW {
        return None;
    }
    let ViewTarget::Item { id, .. } = &hit.target else {
        return None;
    };
    let pane = card_agent(id)?;
    let card = hit.rect;
    if card.width < MIN_ROW_WIDTH || card.height == 0 {
        return None;
    }
    let rect = if card.height > 1 {
        Rect::new(card.right() - MARK_WIDTH - 1, card.y, MARK_WIDTH, 1)
    } else {
        Rect::new(card.right() - MARK_ROOM, card.y, MARK_ROOM, 1)
    };
    Some((rect, pane))
}
