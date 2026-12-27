//! `Run checks` of a pane, and the screen where the user allows commands that
//! are new or changed.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEventKind, MouseButton, MouseEventKind};

use super::*;
use crate::api::schema::{
    Method, ResponseResult, VerifyAllowParams, VerifyInfo, VerifyRunParams, VerifyState,
    VerifyTarget,
};

pub(super) const RUN_LABEL: &str = "Run checks";
const RUN_METHOD: &str = "verify.run";
/// Why: the screen opens when the server answers, and an Enter typed for the
/// pane must not allow commands.
const TYPING_PAUSE: Duration = Duration::from_millis(700);

/// How far the drawn commands scroll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VerifyScroll {
    pub(crate) most: usize,
    /// Rows of commands on the screen.
    pub(crate) page: usize,
    /// The first row on the screen.
    pub(crate) at: usize,
    pub(crate) width: u16,
}

#[derive(Debug)]
pub(super) struct ClientVerifyOverlay {
    pub(super) run: VerifyInfo,
    pub(super) sending: bool,
    pub(super) error: Option<String>,
    pub(super) scroll: usize,
    /// The width `scroll` counts rows at; another width wraps them elsewhere.
    pub(super) width: u16,
    /// When it opened, or got a key that means nothing here.
    pub(super) typed_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VerifyButton {
    Allow,
    /// Shows the next commands: the user allows only what was on the screen.
    More,
    Cancel,
}

impl ClientShellState {
    pub(super) fn offers_checks(&self) -> bool {
        self.endpoint_advertises_method(RUN_METHOD)
    }

    pub(super) fn run_checks(&mut self, pane_id: String, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        self.push_endpoint_method_with_kind(
            Method::VerifyRun(VerifyRunParams {
                pane_id: Some(pane_id),
                task_id: None,
            }),
            PendingEndpointKind::VerifyRun,
            outcome,
        );
    }

    pub(super) fn run_focused_checks(&mut self, outcome: &mut ClientShellInput) {
        let focused = self
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.focused_pane_id.clone());
        if let Some(pane_id) = focused.filter(|_| self.offers_checks()) {
            self.run_checks(pane_id, outcome);
        }
    }

    pub(super) fn ask_to_allow(&mut self, run: VerifyInfo) {
        self.hits.verify_scroll = None;
        self.overlay = Some(ClientShellOverlay::Verify(ClientVerifyOverlay {
            run,
            sending: false,
            error: None,
            scroll: 0,
            width: 0,
            typed_at: Instant::now(),
        }));
    }

    pub(super) fn handle_verify_endpoint_result(
        &mut self,
        kind: PendingEndpointKind,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) {
        self.check_marks.listing.forget();
        if let PendingEndpointKind::VerifyAllow { verify_id } = &kind {
            // Why: another dialog the user opened meanwhile must stay.
            let Some(ClientShellOverlay::Verify(overlay)) = self.overlay.as_mut() else {
                return;
            };
            if overlay.run.verify_id != *verify_id {
                return;
            }
            match result {
                Ok(_) => self.overlay = None,
                Err(error) => {
                    overlay.sending = false;
                    overlay.error = Some(error.message);
                }
            }
            return;
        }
        let Ok(ResponseResult::Verify { verify: run }) = result else {
            return;
        };
        if run.state == VerifyState::Waiting {
            if self.overlay.is_none() {
                self.ask_to_allow(run);
            }
            return;
        }
        let names: Vec<&str> = run.checks.iter().map(|check| check.name.as_str()).collect();
        self.push_endpoint_notice(
            ClientEndpointNoticeKind::Written,
            format!("verify:{}", run.verify_id),
            "Checks are running",
            names.join(", "),
        );
    }

    fn scroll_verify(&mut self, rows: impl FnOnce(isize) -> isize) {
        // Why taken: a second step before the screen is drawn again would pass
        // commands nobody saw.
        let Some(drawn) = self.hits.verify_scroll.take() else {
            return;
        };
        if let Some(ClientShellOverlay::Verify(overlay)) = self.overlay.as_mut() {
            let rows = rows(drawn.page as isize);
            overlay.scroll = drawn.at.saturating_add_signed(rows).min(drawn.most);
            overlay.width = drawn.width;
        }
    }

    fn press_verify_button(&mut self, button: VerifyButton, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::Verify(overlay)) = self.overlay.as_ref() else {
            return;
        };
        let verify_id = overlay.run.verify_id.clone();
        match button {
            VerifyButton::Cancel => {
                // Why cancelled on the server: who asked waits for an answer.
                self.push_endpoint_method(
                    Method::VerifyCancel(VerifyTarget { verify_id }),
                    outcome,
                );
                self.overlay = None;
            }
            VerifyButton::More => self.scroll_verify(|page| page),
            VerifyButton::Allow if overlay.sending => {}
            VerifyButton::Allow => {
                let method = Method::VerifyAllow(VerifyAllowParams {
                    verify_id: verify_id.clone(),
                    definition: overlay.run.definition.clone(),
                });
                let sending = self.push_endpoint_method_with_kind(
                    method,
                    PendingEndpointKind::VerifyAllow { verify_id },
                    outcome,
                );
                if let Some(ClientShellOverlay::Verify(overlay)) = self.overlay.as_mut() {
                    overlay.sending = sending;
                }
            }
        }
    }

    pub(super) fn route_verify_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(ClientShellOverlay::Verify(overlay)) = self.overlay.as_ref() else {
            return false;
        };
        // Why no repeats: a held Enter would allow what it just scrolled to.
        if key.kind != KeyEventKind::Press {
            return true;
        }
        outcome.repaint = true;
        let typing = overlay.typed_at.elapsed() < TYPING_PAUSE;
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        if !modifiers.is_empty() {
            return true;
        }
        match code {
            KeyCode::Esc => self.press_verify_button(VerifyButton::Cancel, outcome),
            KeyCode::Enter if typing => {}
            KeyCode::Enter => match self.hits.verify_scroll {
                Some(drawn) if drawn.at >= drawn.most => {
                    self.press_verify_button(VerifyButton::Allow, outcome);
                }
                _ => self.press_verify_button(VerifyButton::More, outcome),
            },
            KeyCode::Up | KeyCode::Char('k') => self.scroll_verify(|_| -1),
            KeyCode::Down | KeyCode::Char('j') => self.scroll_verify(|_| 1),
            KeyCode::PageUp => self.scroll_verify(|page| -page),
            KeyCode::PageDown => self.scroll_verify(|page| page),
            _ => {
                if let Some(ClientShellOverlay::Verify(overlay)) = self.overlay.as_mut() {
                    overlay.typed_at = Instant::now();
                }
            }
        }
        true
    }

    pub(super) fn route_verify_mouse(
        &mut self,
        kind: MouseEventKind,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !matches!(self.overlay, Some(ClientShellOverlay::Verify(_))) {
            return false;
        }
        match kind {
            MouseEventKind::ScrollUp => self.scroll_verify(|_| -1),
            MouseEventKind::ScrollDown => self.scroll_verify(|_| 1),
            MouseEventKind::Down(MouseButton::Left) => {
                let button = self
                    .hits
                    .verify_buttons
                    .iter()
                    .find(|(rect, _)| super::contains(*rect, point))
                    .map(|(_, button)| *button);
                if let Some(button) = button {
                    self.press_verify_button(button, outcome);
                }
            }
            _ => return true,
        }
        outcome.repaint = true;
        true
    }
}
