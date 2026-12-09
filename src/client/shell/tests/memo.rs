use super::*;

fn shell_state() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state
}

fn open_memo(state: &mut ClientShellState) {
    let labels: Vec<&str> = super::super::global_menu::global_menu_items(&snapshot())
        .into_iter()
        .map(|(label, _)| label)
        .collect();
    state.overlay = Some(ClientShellOverlay::GlobalMenu(ClientGlobalMenuOverlay {
        highlighted: labels
            .iter()
            .position(|label| *label == "memo")
            .expect("memo entry"),
        scroll: 0,
    }));
    state.handle_input_bytes(b"\r");
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Memo(_))));
    state.compose(106, 30).expect("memo frame");
}

fn press(state: &mut ClientShellState, code: KeyCode, modifiers: KeyModifiers) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        code, modifiers,
    ))])
}

fn paste(state: &mut ClientShellState, text: &str) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Paste(text.into())])
}

fn click(state: &mut ClientShellState, column: u16, row: u16) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::empty(),
    })])
}

fn button(state: &ClientShellState, button: MemoButton) -> Rect {
    state
        .hits
        .memo_buttons
        .iter()
        .find(|(_, candidate)| *candidate == button)
        .map(|(rect, _)| *rect)
        .expect("drawn button")
}

fn frame_text(state: &mut ClientShellState) -> String {
    let frame = state.compose(106, 30).expect("memo frame");
    frame_rows(&frame).join("\n")
}

fn copied(outcome: &ClientShellInput) -> Option<&[u8]> {
    outcome.actions.iter().find_map(|action| match action {
        ClientShellAction::ClipboardWrite(bytes) => Some(bytes.as_slice()),
        _ => None,
    })
}

#[test]
fn the_global_menu_lists_memo_between_previews_and_detach() {
    let labels: Vec<&str> = super::super::global_menu::global_menu_items(&snapshot())
        .into_iter()
        .map(|(label, _)| label)
        .collect();
    assert!(
        labels.ends_with(&["previews", "memo", "detach"]),
        "{labels:?}"
    );
}

#[test]
fn the_memo_binding_opens_the_popup() {
    let config: Config = toml::from_str("[keys]\nmemo = \"f9\"\n").expect("config");
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    press(&mut state, KeyCode::F(9), KeyModifiers::empty());
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Memo(_))));
}

#[test]
fn a_terminal_paste_goes_into_the_memo_with_its_lines_not_to_the_pane() {
    let mut state = shell_state();
    open_memo(&mut state);
    let outcome = paste(&mut state, "ssh deploy@host\r\ngit log -5");
    assert_eq!(state.memo.as_str(), "ssh deploy@host\ngit log -5");
    assert!(
        outcome.requests.is_empty(),
        "the pane must not get the paste"
    );
    let text = frame_text(&mut state);
    assert!(text.contains("ssh deploy@host"), "{text}");
    assert!(text.contains("git log -5"), "{text}");
    assert!(text.contains("2 lines"), "{text}");
}

#[test]
fn the_paste_shortcut_reads_the_local_clipboard_into_the_memo() {
    let mut state = shell_state();
    open_memo(&mut state);
    let key = crate::input::TerminalKey::new(KeyCode::Char('v'), KeyModifiers::CONTROL);
    let mut outcome = ClientShellInput::default();
    assert!(state.handle_modal_paste_shortcut_with(&key, &mut outcome, || Some("one\ntwo".into())));
    assert_eq!(state.memo.as_str(), "one\ntwo");
}

#[test]
fn a_clipboard_that_gives_no_text_is_reported_in_the_footer() {
    let mut state = shell_state();
    open_memo(&mut state);
    let key = crate::input::TerminalKey::new(KeyCode::Char('v'), KeyModifiers::CONTROL);
    let mut outcome = ClientShellInput::default();
    assert!(state.handle_modal_paste_shortcut_with(&key, &mut outcome, || None));
    assert!(frame_text(&mut state).contains("clipboard not read"));
}

#[test]
fn clear_stays_in_the_narrowest_popup() {
    let mut state = shell_state();
    open_memo(&mut state);
    paste(&mut state, "one");
    state.compose(30, 20).expect("memo frame");
    let buttons: Vec<MemoButton> = state.hits.memo_buttons.iter().map(|(_, b)| *b).collect();
    assert_eq!(buttons.first(), Some(&MemoButton::Clear), "{buttons:?}");
}

#[test]
fn typing_edits_the_memo_and_enter_breaks_the_line() {
    let mut state = shell_state();
    open_memo(&mut state);
    press(&mut state, KeyCode::Char('a'), KeyModifiers::empty());
    press(&mut state, KeyCode::Enter, KeyModifiers::empty());
    press(&mut state, KeyCode::Char('b'), KeyModifiers::empty());
    press(&mut state, KeyCode::Up, KeyModifiers::empty());
    press(&mut state, KeyCode::Char('x'), KeyModifiers::empty());
    assert_eq!(state.memo.as_str(), "ax\nb", "up keeps the column");
}

#[test]
fn copy_by_key_or_button_puts_the_whole_memo_on_the_clipboard_and_says_copied() {
    let mut state = shell_state();
    open_memo(&mut state);
    paste(&mut state, "one\ntwo");
    let by_key = press(&mut state, KeyCode::Char('s'), KeyModifiers::CONTROL);
    assert_eq!(copied(&by_key), Some(&b"one\ntwo"[..]));
    assert!(frame_text(&mut state).contains("copied"));
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Memo(_))));

    press(&mut state, KeyCode::Char('!'), KeyModifiers::empty());
    assert!(
        !frame_text(&mut state).contains("copied"),
        "an edit clears it"
    );
    let rect = button(&state, MemoButton::Copy);
    let by_button = click(&mut state, rect.x, rect.y);
    assert_eq!(copied(&by_button), Some(&b"one\ntwo!"[..]));
}

#[test]
fn closing_keeps_the_memo_for_the_next_open_and_clear_empties_it() {
    let mut state = shell_state();
    open_memo(&mut state);
    paste(&mut state, "keep me");
    press(&mut state, KeyCode::Esc, KeyModifiers::empty());
    assert!(state.overlay.is_none());

    open_memo(&mut state);
    assert!(frame_text(&mut state).contains("keep me"));
    let rect = button(&state, MemoButton::Clear);
    let outcome = click(&mut state, rect.x, rect.y);
    assert!(state.memo.is_empty());
    assert!(
        copied(&outcome).is_none(),
        "clear leaves the clipboard alone"
    );
}

#[test]
fn a_click_outside_the_popup_closes_it_and_a_click_in_the_text_moves_the_cursor() {
    let mut state = shell_state();
    open_memo(&mut state);
    paste(&mut state, "abc\ndef");
    let body = state.hits.memo_body;
    click(&mut state, body.x + 1, body.y);
    press(&mut state, KeyCode::Char('X'), KeyModifiers::SHIFT);
    assert_eq!(state.memo.as_str(), "aXbc\ndef");

    let popup = state.hits.memo_popup;
    click(&mut state, popup.x.saturating_sub(1), popup.y);
    assert!(state.overlay.is_none());
    assert_eq!(state.memo.as_str(), "aXbc\ndef");
}

#[test]
fn a_paste_past_the_limit_is_refused_and_the_footer_says_too_large() {
    let mut state = shell_state();
    open_memo(&mut state);
    paste(&mut state, "kept");
    paste(
        &mut state,
        &"x".repeat(super::super::memo_editor::MEMO_MAX_BYTES),
    );
    assert_eq!(state.memo.as_str(), "kept");
    assert!(frame_text(&mut state).contains("too large"));
}

#[test]
fn the_popup_follows_the_cursor_past_its_height() {
    let mut state = shell_state();
    open_memo(&mut state);
    let lines: Vec<String> = (1..=60).map(|n| format!("line {n}")).collect();
    paste(&mut state, &lines.join("\n"));
    let text = frame_text(&mut state);
    assert!(text.contains("line 60"), "{text}");
    assert!(!text.contains("line 1 "), "{text}");
    press(&mut state, KeyCode::Home, KeyModifiers::CONTROL);
    let text = frame_text(&mut state);
    assert!(text.contains("line 1 "), "{text}");
}

#[test]
fn a_short_terminal_still_draws_the_popup() {
    let mut state = shell_state();
    open_memo(&mut state);
    paste(&mut state, "abc");
    let frame = state.compose(106, 6).expect("memo frame");
    assert!(frame_rows(&frame).join("\n").contains("memo"));
    assert!(!state.hits.memo_popup.is_empty());
}

#[test]
fn a_narrow_popup_drops_buttons_before_the_too_large_notice() {
    let mut state = shell_state();
    open_memo(&mut state);
    paste(
        &mut state,
        &"x".repeat(super::super::memo_editor::MEMO_MAX_BYTES + 1),
    );
    let frame = state.compose(40, 20).expect("memo frame");
    assert!(frame_rows(&frame).join("\n").contains("too large"));
}

#[test]
fn the_line_count_gives_way_to_the_buttons_in_a_narrow_popup() {
    let mut state = shell_state();
    open_memo(&mut state);
    paste(&mut state, "one\ntwo");
    state.compose(40, 20).expect("memo frame");
    let buttons: Vec<MemoButton> = state.hits.memo_buttons.iter().map(|(_, b)| *b).collect();
    assert!(buttons.contains(&MemoButton::Clear), "{buttons:?}");
}
