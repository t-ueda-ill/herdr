//! The clipboard memo popup: opening it, its keys, buttons and mouse.

use super::memo_editor::MemoKey;
use super::*;
use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};

const WHEEL_ROWS: isize = 3;

/// What the footer says after the last action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::client::shell) enum MemoStatus {
    Copied,
    TooLarge,
    /// The clipboard gave no text: empty, too large to read, or a platform
    /// without a reader (Windows), where the terminal's paste still works.
    Unread,
}

impl MemoStatus {
    pub(in crate::client::shell) fn label(self) -> &'static str {
        match self {
            Self::Copied => "copied",
            Self::TooLarge => "too large",
            Self::Unread => "clipboard not read",
        }
    }
}

#[derive(Debug, Default)]
pub(in crate::client::shell) struct ClientMemoOverlay {
    pub(in crate::client::shell) status: Option<MemoStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::client::shell) enum MemoButton {
    Paste,
    Copy,
    Clear,
    Close,
}

impl MemoButton {
    /// Why `clear` first: it has no key, so a narrow popup must keep it
    /// while the buttons with keys drop off the right.
    pub(in crate::client::shell) const ALL: [(Self, &'static str); 4] = [
        (Self::Clear, "clear"),
        (Self::Paste, "^v paste"),
        (Self::Copy, "^s copy"),
        (Self::Close, "esc"),
    ];
}

impl ClientShellState {
    pub(super) fn open_memo(&mut self) {
        // Why no load from disk: the memo holds clipboard text, which is
        // often a secret, and it is temporary by intent.
        self.overlay = Some(ClientShellOverlay::Memo(ClientMemoOverlay::default()));
    }

    fn set_memo_status(&mut self, status: Option<MemoStatus>) {
        if let Some(ClientShellOverlay::Memo(memo)) = self.overlay.as_mut() {
            memo.status = status;
        }
    }

    /// Says why a paste into the memo did nothing; false without the memo.
    pub(super) fn note_memo_clipboard_unread(&mut self) -> bool {
        let open = matches!(self.overlay, Some(ClientShellOverlay::Memo(_)));
        self.set_memo_status(Some(MemoStatus::Unread));
        open
    }

    fn memo_size(&self) -> (u16, u16) {
        (self.hits.memo_body.width, self.hits.memo_body.height)
    }

    /// Text from the terminal's paste or from the clipboard shortcut.
    pub(super) fn insert_memo_text(&mut self, text: &str) -> bool {
        if !matches!(self.overlay, Some(ClientShellOverlay::Memo(_))) {
            return false;
        }
        let status = match self.memo.insert_text(text) {
            Ok(_) => None,
            Err(super::memo_editor::MemoTooLarge) => Some(MemoStatus::TooLarge),
        };
        self.set_memo_status(status);
        true
    }

    pub(super) fn route_memo_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !matches!(self.overlay, Some(ClientShellOverlay::Memo(_))) {
            return false;
        }
        if key.kind == crossterm::event::KeyEventKind::Release {
            return true;
        }
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        if code == KeyCode::Esc {
            self.press_memo_button(MemoButton::Close, outcome);
            return true;
        }
        if code == KeyCode::Char('s') && modifiers == KeyModifiers::CONTROL {
            self.press_memo_button(MemoButton::Copy, outcome);
            return true;
        }
        // Why here too: the modal paste shortcut is skipped while the files
        // workbench keeps the keys, and the memo still sits above it.
        if super::input::is_modal_paste_shortcut(key) {
            self.press_memo_button(MemoButton::Paste, outcome);
            return true;
        }
        let (width, height) = self.memo_size();
        match self.memo.handle_key(key, width, height) {
            MemoKey::Ignored => {}
            MemoKey::Handled => {
                self.set_memo_status(None);
                outcome.repaint = true;
            }
            MemoKey::TooLarge => {
                self.set_memo_status(Some(MemoStatus::TooLarge));
                outcome.repaint = true;
            }
        }
        true
    }

    pub(super) fn press_memo_button(&mut self, button: MemoButton, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        match button {
            MemoButton::Paste => match crate::platform::read_clipboard_text() {
                Some(text) => {
                    self.insert_memo_text(&text);
                }
                None => {
                    self.note_memo_clipboard_unread();
                }
            },
            MemoButton::Copy => {
                // Why "copied" even when the clipboard held this text already:
                // the clipboard now holds the memo either way.
                outcome.actions.push(ClientShellAction::ClipboardWrite(
                    self.memo.as_str().as_bytes().to_vec(),
                ));
                self.set_memo_status(Some(MemoStatus::Copied));
            }
            MemoButton::Clear => {
                self.memo.clear();
                self.set_memo_status(None);
            }
            MemoButton::Close => self.overlay = None,
        }
    }

    pub(super) fn handle_memo_mouse(
        &mut self,
        mouse: crossterm::event::MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !matches!(self.overlay, Some(ClientShellOverlay::Memo(_))) {
            return false;
        }
        let point = (mouse.column, mouse.row);
        let (width, height) = self.memo_size();
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.memo.scroll_by(-WHEEL_ROWS, width, height);
                outcome.repaint = true;
            }
            MouseEventKind::ScrollDown => {
                self.memo.scroll_by(WHEEL_ROWS, width, height);
                outcome.repaint = true;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                outcome.repaint = true;
                let button = self
                    .hits
                    .memo_buttons
                    .iter()
                    .find(|(rect, _)| contains(*rect, point))
                    .map(|(_, button)| *button);
                let body = self.hits.memo_body;
                if let Some(button) = button {
                    self.press_memo_button(button, outcome);
                } else if contains(body, point) {
                    let row = self.hits.memo_scroll + usize::from(point.1 - body.y);
                    self.memo
                        .place_cursor(row, usize::from(point.0 - body.x), width);
                    self.set_memo_status(None);
                } else if !contains(self.hits.memo_popup, point) {
                    self.overlay = None;
                }
            }
            _ => {}
        }
        true
    }
}
