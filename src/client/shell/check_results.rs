//! What the checks said about an agent's work: the mark beside the agent, and
//! the screen that shows the result and hands a failure back.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};

use super::assumptions::{AgentListing, OFF_HOST_CODE, WAIT_INTERVAL};
use super::endpoint_queries::EndpointQueryKind;
use super::*;
use crate::api::schema::{
    EmptyParams, Method, PaneStanding, ResponseResult, VerifyInfo, VerifySendBackParams,
    VerifyStanding, VerifyState, VerifyStatus, VerifyStatusParams, VerifyTarget,
};

pub(super) const RESULTS_LABEL: &str = "Check results";
const STANDINGS_METHOD: &str = "verify.standings";
/// Why not on narrower rows: two marks would hide which agent they belong to.
const MIN_ROW_WIDTH: u16 = 20;
/// Why: the screen opens on a click, and an Enter typed for the pane must not
/// write to the agent.
const TYPING_PAUSE: Duration = Duration::from_millis(700);

/// How long to look closely once an agent went on or stopped. Why: the server
/// compares the files, and may run the checks, some seconds after that.
const SETTLING: Duration = Duration::from_secs(20);

/// How the agents of the active server stand against their checks.
#[derive(Debug, Default)]
pub(super) struct CheckMarks {
    pub(super) by_pane: HashMap<String, PaneStanding>,
    pub(super) listing: AgentListing,
    /// Where the marks are drawn.
    pub(super) hits: Vec<(Rect, String)>,
}

/// A result as the screen shows it.
#[derive(Debug)]
pub(super) struct ShownResult {
    pub(super) run: VerifyInfo,
    /// The files against that run; none while it runs.
    pub(super) status: Option<VerifyStatus>,
    /// What each check wrote, by name and without what only a terminal
    /// understands. Leaves out those that wrote nothing.
    pub(super) outputs: Vec<(String, String)>,
}

impl ShownResult {
    pub(super) fn outdated(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|status| status.standing == VerifyStanding::Outdated)
    }

    pub(super) fn can_go_back(&self) -> bool {
        self.run.state == VerifyState::Failed && self.status.is_some() && !self.outdated()
    }
}

#[derive(Debug)]
pub(super) enum CheckResultsPage {
    Looking,
    NoResult,
    Failed(String),
    Result(Box<ShownResult>),
}

#[derive(Debug)]
pub(super) struct ClientCheckResultsOverlay {
    /// Tells this opening from others: an answer to a screen that was closed
    /// must not change the next one.
    pub(super) screen: u64,
    pub(super) pane_id: String,
    pub(super) agent: String,
    pub(super) page: CheckResultsPage,
    pub(super) note: TextEditor,
    /// The agent has the failure already.
    pub(super) sent_back: bool,
    /// The agent runs over ssh or in a container; Enter allows it.
    pub(super) allow_off_host: bool,
    pub(super) sending: bool,
    pub(super) error: Option<String>,
    /// Rows of output below the screen. Why from the end: what went wrong is
    /// written last.
    pub(super) from_end: usize,
    shown_at: Instant,
}

impl ClientCheckResultsOverlay {
    pub(super) fn can_send_back(&self) -> bool {
        !self.sent_back
            && matches!(&self.page, CheckResultsPage::Result(result) if result.can_go_back())
    }
}

#[cfg(test)]
impl ClientCheckResultsOverlay {
    pub(super) fn shown_now(&mut self) {
        self.shown_at = Instant::now();
    }

    pub(super) fn shown_long_ago(&mut self) {
        if let Some(earlier) = Instant::now().checked_sub(TYPING_PAUSE + WAIT_INTERVAL) {
            self.shown_at = earlier;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CheckResultsButton {
    SendBack,
    RunAgain,
    Close,
}

fn mark(standing: &PaneStanding, palette: &Palette) -> (&'static str, Style) {
    let dim = Style::default().fg(palette.overlay0);
    match standing.state {
        VerifyState::Running => ("[…]", dim),
        VerifyState::Waiting => (
            "[!]",
            Style::default()
                .fg(palette.yellow)
                .add_modifier(Modifier::BOLD),
        ),
        _ if standing.standing != VerifyStanding::Current => ("[~]", dim),
        VerifyState::Passed if standing.guards_changed => {
            ("[*]", Style::default().fg(palette.yellow))
        }
        // Why not as a pass: the checks may have been made easier.
        VerifyState::Passed if standing.guards_unknown => ("[~]", dim),
        VerifyState::Passed => ("[✓]", Style::default().fg(palette.green)),
        VerifyState::Failed | VerifyState::Changed => (
            "[✗]",
            Style::default()
                .fg(palette.red)
                .add_modifier(Modifier::BOLD),
        ),
        VerifyState::Stopped | VerifyState::Unknown => ("[~]", dim),
    }
}

impl ClientShellState {
    /// Draws the marks `left` cells before the ends of agent rows. `rows` has
    /// where each row's last mark goes and how wide the row is.
    pub(super) fn draw_check_marks(
        &self,
        buffer: &mut Buffer,
        rows: &[(Rect, String, u16)],
        left: u16,
    ) -> Vec<(Rect, String)> {
        let mut placed = Vec::new();
        for (beside, pane, width) in rows {
            let Some(standing) = self.check_marks.by_pane.get(pane) else {
                continue;
            };
            if *width < MIN_ROW_WIDTH {
                continue;
            }
            let rect = Rect::new(beside.x - left, beside.y, beside.width, 1);
            let (text, style) = mark(standing, &self.config.palette);
            super::render::put_text(
                buffer,
                rect.x,
                rect.y,
                rect.width,
                &format!("{text:>width$}", width = usize::from(rect.width)),
                style,
            );
            placed.push((rect, pane.clone()));
        }
        placed
    }

    pub(super) fn reset_check_marks(&mut self) {
        self.check_marks = CheckMarks::default();
    }

    /// Lists the standings again when something may have changed. Runs on the
    /// timer.
    pub(crate) fn sync_check_marks(&mut self, now: Instant, outcome: &mut ClientShellInput) {
        let endpoint_id = self.active_endpoint_id.clone();
        if !self.endpoint_advertises(&endpoint_id, STANDINGS_METHOD) {
            return;
        }
        self.follow_shown_run(outcome);
        let Some(agents) = self.snapshot.as_deref().map(AgentListing::agents) else {
            return;
        };
        let marks = &self.check_marks;
        let runs = marks
            .by_pane
            .values()
            .any(|standing| standing.state == VerifyState::Running)
            || !marks.by_pane.is_empty() && marks.listing.changed_within(now, SETTLING);
        if self.check_marks.listing.is_due(now, &agents, runs)
            && self.query_endpoint(
                &endpoint_id,
                Method::VerifyStandings(EmptyParams::default()),
                EndpointQueryKind::Standings,
                outcome,
            )
        {
            self.check_marks.listing.listed(now, agents);
        }
    }

    /// Shows how the run on the screen ended once it did. Why by its own id:
    /// a run that was stopped does not stand for its agent any more.
    fn follow_shown_run(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::CheckResults(overlay)) = self.overlay.as_mut() else {
            return;
        };
        let CheckResultsPage::Result(result) = &overlay.page else {
            return;
        };
        let runs = self
            .check_marks
            .by_pane
            .get(&overlay.pane_id)
            .is_some_and(|standing| {
                standing.verify_id == result.run.verify_id && !standing.state.is_finished()
            });
        // Why with a pause: an agent that went to another folder has no
        // standing here, and its run can go on for long.
        if result.run.state.is_finished() || runs || overlay.shown_at.elapsed() < WAIT_INTERVAL {
            return;
        }
        overlay.shown_at = Instant::now();
        let (screen, verify_id) = (overlay.screen, result.run.verify_id.clone());
        self.read_check_output(screen, verify_id, None, outcome);
    }

    pub(super) fn receive_standings(
        &mut self,
        endpoint_id: &ClientEndpointId,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> bool {
        let Ok(ResponseResult::VerifyStandings { standings }) = result else {
            return false;
        };
        if *endpoint_id != self.active_endpoint_id {
            return false;
        }
        let by_pane: HashMap<_, _> = standings
            .into_iter()
            .map(|standing| (standing.pane_id.clone(), standing))
            .collect();
        let changed = by_pane != self.check_marks.by_pane;
        self.check_marks.by_pane = by_pane;
        self.refresh_sent_back();
        changed
    }

    /// Whether the agent has the failure on the screen, not an older one.
    fn refresh_sent_back(&mut self) {
        let Some(ClientShellOverlay::CheckResults(overlay)) = self.overlay.as_mut() else {
            return;
        };
        let CheckResultsPage::Result(result) = &overlay.page else {
            return;
        };
        overlay.sent_back =
            self.check_marks
                .by_pane
                .get(&overlay.pane_id)
                .is_some_and(|standing| {
                    standing.verify_id == result.run.verify_id && standing.sent_back.is_some()
                });
    }

    pub(super) fn offers_check_results(&self, pane_id: &str) -> bool {
        self.check_marks.by_pane.contains_key(pane_id)
    }

    pub(super) fn show_focused_check_results(&mut self, outcome: &mut ClientShellInput) {
        let focused = self
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.focused_pane_id.clone());
        if let Some(pane_id) = focused.filter(|_| self.endpoint_advertises_method(STANDINGS_METHOD))
        {
            self.show_check_results(pane_id, outcome);
        }
    }

    /// Opens the screen, or the one that allows the commands while they wait.
    pub(super) fn show_check_results(&mut self, pane_id: String, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        let standing = self.check_marks.by_pane.get(&pane_id);
        // Why read and not started: the list can be some seconds old, and a run
        // that no longer waits must not start again.
        let open = standing
            .filter(|standing| !standing.state.is_finished())
            .map(|standing| standing.verify_id.clone());
        let agent = self.agent_title(&pane_id);
        // Opening sends a request, so the next one has another number.
        let screen = self.next_request_id;
        self.overlay = Some(ClientShellOverlay::CheckResults(
            ClientCheckResultsOverlay {
                screen,
                pane_id: pane_id.clone(),
                agent,
                page: CheckResultsPage::Looking,
                note: TextEditor::new("", false),
                sent_back: false,
                allow_off_host: false,
                sending: false,
                error: None,
                from_end: 0,
                shown_at: Instant::now(),
            },
        ));
        let asked = match open {
            Some(verify_id) => self.read_check_output(screen, verify_id, None, outcome),
            // Why compared again: files can change with no agent at work.
            None => self.compare_checked_files(screen, pane_id, outcome),
        };
        if !asked {
            self.overlay = None;
        }
    }

    fn compare_checked_files(
        &mut self,
        screen: u64,
        pane_id: String,
        outcome: &mut ClientShellInput,
    ) -> bool {
        self.push_endpoint_method_with_kind(
            Method::VerifyStatus(VerifyStatusParams {
                pane_id: Some(pane_id),
                task_id: None,
            }),
            PendingEndpointKind::VerifyStatus { screen },
            outcome,
        )
    }

    fn read_check_output(
        &mut self,
        screen: u64,
        verify_id: String,
        status: Option<Box<VerifyStatus>>,
        outcome: &mut ClientShellInput,
    ) -> bool {
        self.push_endpoint_method_with_kind(
            Method::VerifyGet(VerifyTarget { verify_id }),
            PendingEndpointKind::VerifyOutput { screen, status },
            outcome,
        )
    }

    pub(super) fn handle_check_results_endpoint_result(
        &mut self,
        kind: PendingEndpointKind,
        result: Result<ResponseResult, ClientShellEndpointError>,
        outcome: &mut ClientShellInput,
    ) {
        self.check_marks.listing.forget();
        let (PendingEndpointKind::VerifyStatus { screen }
        | PendingEndpointKind::VerifyOutput { screen, .. }
        | PendingEndpointKind::VerifySendBack { screen }) = &kind
        else {
            return;
        };
        let screen = *screen;
        let Some(ClientShellOverlay::CheckResults(overlay)) = self.overlay.as_mut() else {
            return;
        };
        if overlay.screen != screen {
            return;
        }
        let pane_id = overlay.pane_id.clone();
        match (kind, result) {
            (PendingEndpointKind::VerifySendBack { .. }, Ok(_)) => self.overlay = None,
            (PendingEndpointKind::VerifySendBack { .. }, Err(error)) => {
                overlay.sending = false;
                if error.code.as_deref() == Some(OFF_HOST_CODE) {
                    overlay.allow_off_host = true;
                } else {
                    overlay.error = Some(error.message);
                }
            }
            (_, Err(error)) => overlay.page = CheckResultsPage::Failed(error.message),
            (
                PendingEndpointKind::VerifyStatus { .. },
                Ok(ResponseResult::VerifyStatus { status }),
            ) => match &status.verify {
                None => overlay.page = CheckResultsPage::NoResult,
                Some(run) => {
                    let verify_id = run.verify_id.clone();
                    self.read_check_output(screen, verify_id, Some(Box::new(status)), outcome);
                }
            },
            (
                PendingEndpointKind::VerifyOutput { status, .. },
                Ok(ResponseResult::Verify { verify: run }),
            ) => {
                if run.state == VerifyState::Waiting {
                    self.ask_to_allow(run);
                    return;
                }
                // Why: it ran when the mark was pressed, and only a compared
                // failure can go back. A stopped one says nothing of the files.
                if status.is_none() && run.state.is_finished() && run.state != VerifyState::Stopped
                {
                    self.compare_checked_files(screen, pane_id, outcome);
                    return;
                }
                let outputs = run
                    .checks
                    .iter()
                    .filter_map(|check| {
                        let written = crate::verify::send_back::plain(check.output.as_deref()?);
                        (!written.is_empty()).then(|| (check.name.clone(), written))
                    })
                    .collect();
                overlay.page = CheckResultsPage::Result(Box::new(ShownResult {
                    outputs,
                    run,
                    status: status.map(|status| *status),
                }));
                overlay.shown_at = Instant::now();
                self.refresh_sent_back();
            }
            _ => {}
        }
    }

    fn press_check_results_button(
        &mut self,
        button: CheckResultsButton,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::CheckResults(overlay)) = self.overlay.as_mut() else {
            return;
        };
        let (screen, pane_id) = (overlay.screen, overlay.pane_id.clone());
        match button {
            CheckResultsButton::Close => self.overlay = None,
            CheckResultsButton::RunAgain => {
                self.overlay = None;
                self.run_checks(pane_id, outcome);
            }
            CheckResultsButton::SendBack => {
                if overlay.sending || !overlay.can_send_back() {
                    return;
                }
                let CheckResultsPage::Result(result) = &overlay.page else {
                    return;
                };
                let note = overlay.note.as_str().trim();
                let method = Method::VerifySendBack(VerifySendBackParams {
                    verify_id: result.run.verify_id.clone(),
                    pane_id,
                    note: (!note.is_empty()).then(|| note.to_owned()),
                    allow_off_host: overlay.allow_off_host,
                });
                overlay.error = None;
                let sending = self.push_endpoint_method_with_kind(
                    method,
                    PendingEndpointKind::VerifySendBack { screen },
                    outcome,
                );
                if let Some(ClientShellOverlay::CheckResults(overlay)) = self.overlay.as_mut() {
                    overlay.sending = sending;
                }
            }
        }
    }

    fn scroll_check_results(&mut self, up: isize) {
        let most = self.hits.check_results_max_scroll;
        if let Some(ClientShellOverlay::CheckResults(overlay)) = self.overlay.as_mut() {
            overlay.from_end = overlay.from_end.saturating_add_signed(up).min(most);
        }
    }

    pub(super) fn insert_check_results_text(&mut self, text: &str) -> bool {
        let Some(ClientShellOverlay::CheckResults(overlay)) = self.overlay.as_mut() else {
            return false;
        };
        if overlay.can_send_back() && !overlay.allow_off_host {
            overlay.note.insert(text);
        }
        true
    }

    pub(super) fn route_check_results_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(ClientShellOverlay::CheckResults(overlay)) = self.overlay.as_mut() else {
            return false;
        };
        if key.kind == KeyEventKind::Release {
            return true;
        }
        outcome.repaint = true;
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        match (code, modifiers) {
            (KeyCode::Esc, _) => {
                self.press_check_results_button(CheckResultsButton::Close, outcome);
            }
            (KeyCode::Char('r'), KeyModifiers::CONTROL) => {
                self.press_check_results_button(CheckResultsButton::RunAgain, outcome);
            }
            // Why no repeats: a held Enter would allow what it just asked.
            (KeyCode::Enter, _)
                if key.kind != KeyEventKind::Press || overlay.shown_at.elapsed() < TYPING_PAUSE => {
            }
            (KeyCode::Enter, _) => {
                self.press_check_results_button(CheckResultsButton::SendBack, outcome);
            }
            (KeyCode::Up, _) => self.scroll_check_results(1),
            (KeyCode::Down, _) => self.scroll_check_results(-1),
            (KeyCode::PageUp, _) => self.scroll_check_results(10),
            (KeyCode::PageDown, _) => self.scroll_check_results(-10),
            _ if overlay.can_send_back() && !overlay.allow_off_host => {
                overlay.note.handle_key(key);
            }
            _ => {}
        }
        true
    }

    /// A press on a mark, or anywhere while the screen is open.
    pub(super) fn route_check_results_mouse(
        &mut self,
        kind: MouseEventKind,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        match self.overlay.as_ref() {
            Some(ClientShellOverlay::CheckResults(_)) => {}
            None if kind == MouseEventKind::Down(MouseButton::Left)
                && !self.marks_are_covered(point) =>
            {
                let pane = self
                    .check_marks
                    .hits
                    .iter()
                    .find(|(rect, _)| super::contains(*rect, point))
                    .map(|(_, pane)| pane.clone());
                let Some(pane) = pane else {
                    return false;
                };
                self.show_check_results(pane, outcome);
                return true;
            }
            _ => return false,
        }
        match kind {
            MouseEventKind::ScrollUp => self.scroll_check_results(1),
            MouseEventKind::ScrollDown => self.scroll_check_results(-1),
            MouseEventKind::Down(MouseButton::Left) => {
                let button = self
                    .hits
                    .check_results_buttons
                    .iter()
                    .find(|(rect, _)| super::contains(*rect, point))
                    .map(|(_, button)| *button);
                if let Some(button) = button {
                    self.press_check_results_button(button, outcome);
                }
            }
            _ => return true,
        }
        outcome.repaint = true;
        true
    }
}
