//! Window keys and pointer events as the pane input the server encodes for
//! the child application. Kept free of GPUI types so the mapping is tested
//! on its own.

use herdr::protocol::{
    ClientKeyCode, ClientKeyKind, ClientMouseButton, ClientMouseKind, ClientMousePosition,
    ClientPaneInputEvent,
};

/// Modifier bits as the pane input carries them (crossterm's layout).
pub const SHIFT: u8 = 0b0001;
pub const CONTROL: u8 = 0b0010;
pub const ALT: u8 = 0b0100;
pub const SUPER: u8 = 0b1000;

/// One key press as the window reports it.
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyPress<'a> {
    /// The key's name: `enter`, `left`, `f5`, or the character for others.
    pub key: &'a str,
    /// The text the key types with its modifiers, when it types any.
    pub key_char: Option<&'a str>,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
}

impl KeyPress<'_> {
    fn modifiers(&self) -> u8 {
        let mut bits = 0;
        if self.shift {
            bits |= SHIFT;
        }
        if self.control {
            bits |= CONTROL;
        }
        if self.alt {
            bits |= ALT;
        }
        if self.platform {
            bits |= SUPER;
        }
        bits
    }
}

fn named_key(key: &str) -> Option<ClientKeyCode> {
    Some(match key {
        "enter" => ClientKeyCode::Enter,
        "backspace" => ClientKeyCode::Backspace,
        "tab" => ClientKeyCode::Tab,
        "escape" => ClientKeyCode::Esc,
        "left" => ClientKeyCode::Left,
        "right" => ClientKeyCode::Right,
        "up" => ClientKeyCode::Up,
        "down" => ClientKeyCode::Down,
        "home" => ClientKeyCode::Home,
        "end" => ClientKeyCode::End,
        "pageup" => ClientKeyCode::PageUp,
        "pagedown" => ClientKeyCode::PageDown,
        "delete" => ClientKeyCode::Delete,
        "insert" => ClientKeyCode::Insert,
        "space" => ClientKeyCode::Char(' '),
        _ => {
            let number = key.strip_prefix('f')?.parse::<u8>().ok()?;
            (1..=24)
                .contains(&number)
                .then_some(ClientKeyCode::F(number))?
        }
    })
}

/// The pane input for a key press, or `None` for a lone modifier.
pub fn key_event(press: KeyPress<'_>) -> Option<ClientPaneInputEvent> {
    let mut modifiers = press.modifiers();
    let code = match named_key(press.key) {
        Some(ClientKeyCode::Tab) if press.shift => {
            modifiers &= !SHIFT;
            ClientKeyCode::BackTab
        }
        Some(code) => code,
        None => {
            let mut chars = press.key.chars();
            let character = chars.next()?;
            if chars.next().is_some() {
                // A multi-character name such as `shift` or `capslock`.
                return None;
            }
            ClientKeyCode::Char(character)
        }
    };
    // Why the typed text only without control or alt: those chords are
    // commands to the application, which reads them from the code.
    let generated_text = press
        .key_char
        .filter(|_| !press.control && !press.alt && !press.platform)
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
        .map(str::to_owned);
    let shifted_codepoint = generated_text
        .as_deref()
        .filter(|_| press.shift)
        .and_then(|text| text.chars().next())
        .map(u32::from);
    Some(ClientPaneInputEvent::Key {
        code,
        modifiers,
        kind: ClientKeyKind::Press,
        repeat_count: 1,
        shifted_codepoint,
        generated_text,
        tracks_release: false,
        physical_key_id: None,
        windows_record: None,
    })
}

/// Each character of text being composed with the cell it starts at and
/// how many cells it takes, the way the terminal will lay it out once
/// committed. Why per character: a wide character takes two cells, and the
/// window's own text layout would not line up with the grid.
pub fn preedit_cells(text: &str) -> Vec<(String, u16, u16)> {
    let mut column = 0u16;
    text.chars()
        .map(|character| {
            let width = unicode_width::UnicodeWidthChar::width(character).unwrap_or(0) as u16;
            let cell = (character.to_string(), column, width);
            column = column.saturating_add(width);
            cell
        })
        .collect()
}

/// The cells the composed text covers before a UTF-16 offset into it.
pub fn preedit_columns(text: &str, offset_utf16: usize) -> u16 {
    let mut units = 0;
    let mut columns = 0u16;
    for character in text.chars() {
        if units >= offset_utf16 {
            break;
        }
        units += character.len_utf16();
        columns = columns
            .saturating_add(unicode_width::UnicodeWidthChar::width(character).unwrap_or(0) as u16);
    }
    columns
}

/// Committed IME text goes to the pane as typed text.
pub fn text_event(text: &str) -> Option<ClientPaneInputEvent> {
    (!text.is_empty()).then(|| ClientPaneInputEvent::TextCommit(text.to_owned()))
}

/// A pointer event at a pane cell.
pub fn mouse_event(
    kind: ClientMouseKind,
    column: u16,
    row: u16,
    modifiers: u8,
) -> ClientPaneInputEvent {
    ClientPaneInputEvent::Mouse {
        kind,
        position: ClientMousePosition::Cell { column, row },
        geometry: None,
        modifiers,
        lines: u16::from(matches!(
            kind,
            ClientMouseKind::ScrollUp | ClientMouseKind::ScrollDown
        )),
    }
}

pub fn button(index: u8) -> ClientMouseButton {
    match index {
        1 => ClientMouseButton::Middle,
        2 => ClientMouseButton::Right,
        _ => ClientMouseButton::Left,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code_and_text(event: Option<ClientPaneInputEvent>) -> (ClientKeyCode, u8, Option<String>) {
        match event {
            Some(ClientPaneInputEvent::Key {
                code,
                modifiers,
                generated_text,
                ..
            }) => (code, modifiers, generated_text),
            other => panic!("not a key: {other:?}"),
        }
    }

    #[test]
    fn composing_text_takes_two_cells_for_each_wide_character() {
        assert_eq!(
            preedit_cells("あaZ"),
            vec![
                ("あ".to_owned(), 0, 2),
                ("a".to_owned(), 2, 1),
                ("Z".to_owned(), 3, 1)
            ]
        );
        assert_eq!(preedit_columns("あああZ", 0), 0);
        assert_eq!(
            preedit_columns("あああZ", 2),
            4,
            "offsets count UTF-16 units"
        );
        assert_eq!(preedit_columns("あああZ", 4), 7);
        assert_eq!(preedit_columns("あ", 9), 2, "past the end stops at the end");
    }

    #[test]
    fn a_typed_letter_carries_its_text() {
        let (code, modifiers, text) = code_and_text(key_event(KeyPress {
            key: "a",
            key_char: Some("a"),
            ..Default::default()
        }));
        assert_eq!(code, ClientKeyCode::Char('a'));
        assert_eq!(modifiers, 0);
        assert_eq!(text.as_deref(), Some("a"));
    }

    #[test]
    fn a_control_chord_sends_the_code_without_text() {
        let (code, modifiers, text) = code_and_text(key_event(KeyPress {
            key: "c",
            key_char: Some("c"),
            control: true,
            ..Default::default()
        }));
        assert_eq!(code, ClientKeyCode::Char('c'));
        assert_eq!(modifiers, CONTROL);
        assert_eq!(text, None);
    }

    #[test]
    fn named_keys_map_to_their_codes() {
        for (key, expected) in [
            ("enter", ClientKeyCode::Enter),
            ("escape", ClientKeyCode::Esc),
            ("pagedown", ClientKeyCode::PageDown),
            ("f5", ClientKeyCode::F(5)),
            ("space", ClientKeyCode::Char(' ')),
        ] {
            let (code, _, _) = code_and_text(key_event(KeyPress {
                key,
                ..Default::default()
            }));
            assert_eq!(code, expected, "{key}");
        }
    }

    #[test]
    fn shift_tab_is_back_tab() {
        let (code, modifiers, _) = code_and_text(key_event(KeyPress {
            key: "tab",
            shift: true,
            ..Default::default()
        }));
        assert_eq!(code, ClientKeyCode::BackTab);
        assert_eq!(modifiers, 0);
    }

    #[test]
    fn a_lone_modifier_sends_nothing() {
        assert!(key_event(KeyPress {
            key: "shift",
            shift: true,
            ..Default::default()
        })
        .is_none());
    }

    #[test]
    fn committed_ime_text_is_typed_text() {
        assert_eq!(
            text_event("日本語"),
            Some(ClientPaneInputEvent::TextCommit("日本語".into()))
        );
        assert_eq!(text_event(""), None);
    }

    #[test]
    fn a_wheel_step_scrolls_one_line() {
        let ClientPaneInputEvent::Mouse {
            lines, position, ..
        } = mouse_event(ClientMouseKind::ScrollDown, 3, 4, 0)
        else {
            panic!("not a mouse event");
        };
        assert_eq!(lines, 1);
        assert_eq!(position, ClientMousePosition::Cell { column: 3, row: 4 });
    }
}
