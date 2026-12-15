use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use std::path::PathBuf;

use super::*;
use crate::config::Config;
use crate::input::TerminalKey;
use crate::raw_input::RawInputEvent;
use crate::screen_layout::model::BuiltinView;

const MINE: &str = r#"# My layout.
title = "Mine"

[root]
type = "row"
children = [
  # the spaces on the left
  { view = "builtin:spaces", size = { cells = 30 } },
  { type = "column", children = [
    { view = "builtin:tabs" },
    { view = "builtin:main" },
  ] },
]
"#;

/// A folder of its own for each test.
fn layouts_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "herdr-layout-edit-{test}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("layouts");
    dir
}

/// A shell drawing `name`, with `dir` read.
fn shell_on(name: &str, dir: &Path) -> ClientShellState {
    let mut config = Config::default();
    config.ui.layout = Some(name.into());
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(crate::client::shell::tests::snapshot()));
    state.set_pane_surface(crate::client::shell::tests::surface());
    state.layout_store.scan(dir);
    state.apply_layout(&mut ClientShellInput::default());
    state
}

/// Editing `mine.toml`, composed once so the headers are hit.
fn editing(test: &str) -> (ClientShellState, PathBuf) {
    let dir = layouts_dir(test);
    std::fs::write(dir.join("mine.toml"), MINE).expect("mine");
    let mut state = shell_on("mine", &dir);
    state.begin_layout_edit_in(&dir, &mut ClientShellInput::default());
    compose(&mut state);
    (state, dir)
}

fn compose(state: &mut ClientShellState) {
    // Why 120 wide: a narrower window keeps the compact arrangement.
    state.compose(120, 32).expect("composed");
}

fn mouse(state: &mut ClientShellState, kind: MouseEventKind, point: (u16, u16)) {
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind,
        column: point.0,
        row: point.1,
        modifiers: KeyModifiers::NONE,
    })]);
}

fn press(state: &mut ClientShellState, code: KeyCode, modifiers: KeyModifiers) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(code, modifiers))])
}

fn header(state: &ClientShellState, name: &str) -> Rect {
    let edit = state.layout_edit.as_ref().expect("editing");
    edit.hits
        .headers
        .iter()
        .find(|(_, _, label)| label == name)
        .map(|(rect, _, _)| *rect)
        .unwrap_or_else(|| panic!("no header {name}: {:?}", edit.hits.headers))
}

fn slot(state: &ClientShellState, view: BuiltinView) -> Rect {
    state
        .layout_hits
        .as_deref()
        .and_then(|cut| cut.builtin(view))
        .expect("drawn")
}

fn file(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("mine.toml")).expect("file")
}

#[test]
fn a_drop_takes_the_nearest_edge_or_the_middle() {
    let rect = Rect::new(10, 10, 30, 12);
    assert_eq!(drop_side(rect, (10, 15)), Side::Left);
    assert_eq!(drop_side(rect, (39, 15)), Side::Right);
    assert_eq!(drop_side(rect, (25, 10)), Side::Top);
    assert_eq!(drop_side(rect, (25, 21)), Side::Bottom);
    assert_eq!(drop_side(rect, (25, 16)), Side::Center);
    for side in [
        Side::Left,
        Side::Right,
        Side::Top,
        Side::Bottom,
        Side::Center,
    ] {
        let zone = drop_zone(rect, side);
        assert_eq!(zone.intersection(rect), zone, "{side:?} stays inside");
    }
}

#[test]
fn every_part_gets_a_header_and_the_bar_its_buttons() {
    let (state, _dir) = editing("headers");
    let edit = state.layout_edit.as_ref().expect("editing");
    let mut names: Vec<&str> = edit
        .hits
        .headers
        .iter()
        .map(|(_, _, n)| n.as_str())
        .collect();
    names.sort();
    assert_eq!(names, vec!["main", "spaces", "tabs"]);
    assert!(!edit.hits.add.is_empty() && !edit.hits.undo.is_empty() && !edit.hits.done.is_empty());
}

#[test]
fn dragging_a_header_to_another_parts_edge_moves_it_in_the_file_and_on_screen() {
    let (mut state, dir) = editing("move");
    let from = header(&state, "spaces");
    let main = slot(&state, BuiltinView::Main);
    let to = (main.right() - 1, main.y + main.height / 2);

    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (from.x + 2, from.y),
    );
    mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), to);
    mouse(&mut state, MouseEventKind::Up(MouseButton::Left), to);

    let text = file(&dir);
    assert!(text.starts_with("# My layout.\n"), "{text}");
    let layout = crate::screen_layout::parse::parse_layout(&text).expect("reads");
    // The row left with the column alone gave way to it; the spaces went
    // beside the terminals in a new row, with their comment and width.
    assert_eq!(
        edit::path_of(&layout, &ViewRef::Builtin(BuiltinView::Spaces)),
        Some(vec![1, 1]),
        "{text}"
    );
    assert_eq!(
        text.matches("# the spaces on the left").count(),
        1,
        "{text}"
    );
    assert!(text.contains("size = { cells = 30 }"), "{text}");
    // The terminals of the new size arrive.
    state.set_pane_surface(crate::client::shell::tests::surface());
    compose(&mut state);
    assert!(slot(&state, BuiltinView::Spaces).x > slot(&state, BuiltinView::Main).x);
}

#[test]
fn undo_puts_the_file_back_until_someone_else_changes_it() {
    let (mut state, dir) = editing("undo");
    let close = state.layout_edit.as_ref().expect("editing").hits.closes[0].0;
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (close.x + 1, close.y),
    );
    assert_ne!(file(&dir), MINE);

    press(&mut state, KeyCode::Char('u'), KeyModifiers::NONE);
    assert_eq!(file(&dir), MINE);

    state.set_pane_surface(crate::client::shell::tests::surface());
    compose(&mut state);
    let close = state.layout_edit.as_ref().expect("editing").hits.closes[0].0;
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (close.x + 1, close.y),
    );
    std::fs::write(dir.join("mine.toml"), "# theirs\n").expect("theirs");
    press(&mut state, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(file(&dir), "# theirs\n", "their change stays");
}

#[test]
fn a_view_from_the_add_list_lands_where_the_next_click_falls() {
    let (mut state, dir) = editing("add");
    let add = state.layout_edit.as_ref().expect("editing").hits.add;
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (add.x + 1, add.y),
    );
    let Some(super::super::layout_mouse::LayoutMenu {
        offers: super::super::layout_mouse::LayoutMenuFor::AddView { views, .. },
        ..
    }) = state.layout_menu.as_ref()
    else {
        panic!("no add list");
    };
    let usage = views
        .iter()
        .position(|view| view == "builtin:usage")
        .expect("usage offered");
    state.run_layout_menu_entry(usage, &mut ClientShellInput::default());
    let spaces = slot(&state, BuiltinView::Spaces);

    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        // The row above the bar, which lies over the last one.
        (spaces.x + 2, spaces.bottom() - 2),
    );

    let text = file(&dir);
    let layout = crate::screen_layout::parse::parse_layout(&text).expect("reads");
    assert_eq!(
        edit::path_of(&layout, &ViewRef::Builtin(BuiltinView::Usage)),
        Some(vec![0, 1]),
        "under the spaces: {text}"
    );
}

#[test]
fn editing_a_built_in_layout_edits_a_copy_of_it() {
    let dir = layouts_dir("copy");
    let mut state = shell_on("herdr.focus", &dir);

    state.begin_layout_edit_in(&dir, &mut ClientShellInput::default());

    let edit = state.layout_edit.as_ref().expect("editing");
    assert_eq!(edit.name, "herdr-focus-copy");
    assert!(edit.file.file.exists());
    assert_eq!(state.chosen_layout_name(), "herdr-focus-copy");
}

#[test]
fn escape_lets_go_first_then_ends_the_edit_and_keys_stay_with_it() {
    let (mut state, _dir) = editing("escape");
    let from = header(&state, "tabs");
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (from.x + 2, from.y),
    );

    let typed = press(&mut state, KeyCode::Char('x'), KeyModifiers::NONE);
    assert!(typed.requests.is_empty(), "no key reaches the terminals");
    press(&mut state, KeyCode::Esc, KeyModifiers::NONE);
    assert!(state.layout_edit.as_ref().expect("editing").held.is_none());
    press(&mut state, KeyCode::Esc, KeyModifiers::NONE);
    assert!(state.layout_edit.is_none());
}

#[test]
fn choosing_another_layout_ends_the_edit() {
    let (mut state, _dir) = editing("switch");
    state.run_layout_command(
        &crate::screen_layout::model::Command::Layout("herdr.focus".into()),
        &mut ClientShellInput::default(),
    );
    compose(&mut state);
    assert!(state.layout_edit.is_none());
}

#[test]
fn a_view_placed_twice_gets_a_header_for_each_place_and_its_close_takes_out_that_one() {
    let dir = layouts_dir("twice");
    std::fs::write(
        dir.join("mine.toml"),
        r#"[root]
type = "row"
children = [
  { view = "builtin:main" },
  { view = "ex.notes", options = { compact = true } },
  { view = "ex.notes" },
]
"#,
    )
    .expect("mine");
    let mut state = shell_on("mine", &dir);
    state.begin_layout_edit_in(&dir, &mut ClientShellInput::default());
    compose(&mut state);
    let closes = state
        .layout_edit
        .as_ref()
        .map(|edit| edit.hits.closes.clone())
        .expect("editing");
    let (close, path) = closes.last().cloned().expect("a close per part");
    assert_eq!(path, vec![2]);
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (close.x + 1, close.y),
    );
    let text = file(&dir);
    assert!(text.contains("compact = true"), "the first stays: {text}");
    assert_eq!(text.matches("ex.notes").count(), 1, "{text}");
}

#[test]
fn a_screen_too_narrow_for_the_layout_ends_the_edit() {
    let (mut state, _dir) = editing("narrow");
    let narrow = state.config.mobile_width_threshold;
    let _ = state.compose(narrow, 30);
    assert!(state.layout_edit.is_none());
}

#[test]
fn a_press_before_the_changed_layout_is_drawn_changes_nothing() {
    let (mut state, dir) = editing("stale");
    let closes = state
        .layout_edit
        .as_ref()
        .map(|edit| edit.hits.closes.clone())
        .expect("editing");
    let (first, _) = closes[0];
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (first.x + 1, first.y),
    );
    let after_one = file(&dir);
    assert_ne!(after_one, MINE);
    // No new terminals yet, so the frame draws no headers.
    compose(&mut state);
    for (rect, _) in &closes[1..] {
        mouse(
            &mut state,
            MouseEventKind::Down(MouseButton::Left),
            (rect.x + 1, rect.y),
        );
    }
    assert_eq!(file(&dir), after_one);
}

#[test]
fn a_stacks_tab_still_switches_so_the_part_behind_it_gets_a_header() {
    let dir = layouts_dir("stack-tab");
    std::fs::write(
        dir.join("mine.toml"),
        r#"[root]
type = "row"
children = [
  { type = "stack", id = "side", tabs = true, size = { cells = 30 }, children = [
    { id = "spaces", view = "builtin:spaces" },
    { id = "tabs", view = "builtin:tabs" },
  ] },
  { view = "builtin:main" },
]
"#,
    )
    .expect("mine");
    let mut state = shell_on("mine", &dir);
    state.begin_layout_edit_in(&dir, &mut ClientShellInput::default());
    compose(&mut state);
    let tab = state
        .layout_hits
        .as_deref()
        .and_then(|cut| cut.strips.first())
        .and_then(|strip| strip.tabs.iter().find(|tab| tab.child == "tabs"))
        .map(|tab| tab.rect)
        .expect("the tabs tab");
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (tab.x, tab.y),
    );
    mouse(
        &mut state,
        MouseEventKind::Up(MouseButton::Left),
        (tab.x, tab.y),
    );
    state.set_pane_surface(crate::client::shell::tests::surface());
    compose(&mut state);
    assert!(state.layout_edit.is_some());
    header(&state, "tabs");
}

#[test]
fn a_click_on_the_bar_while_a_new_view_is_held_places_nothing() {
    let (mut state, dir) = editing("bar-held");
    state.hold_new_view("builtin:files".into());
    let done = state.layout_edit.as_ref().expect("editing").hits.done;
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (done.x + 1, done.y),
    );
    assert_eq!(file(&dir), MINE);
    assert!(state.layout_edit.is_none());
}

#[test]
fn the_bar_takes_its_clicks_before_a_stacks_tabs_under_it() {
    let dir = layouts_dir("bar-over-tabs");
    std::fs::write(
        dir.join("mine.toml"),
        r#"[root]
type = "stack"
id = "all"
tabs = true
tab_side = "bottom"
children = [
  { id = "main", view = "builtin:main" },
  { id = "spaces", view = "builtin:spaces" },
]
"#,
    )
    .expect("mine");
    let mut state = shell_on("mine", &dir);
    state.begin_layout_edit_in(&dir, &mut ClientShellInput::default());
    compose(&mut state);
    let done = state.layout_edit.as_ref().expect("editing").hits.done;
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (done.x + 1, done.y),
    );
    assert!(state.layout_edit.is_none());
}

#[test]
fn a_part_let_go_over_the_bar_is_dropped_nowhere() {
    let (mut state, dir) = editing("let-go-on-bar");
    let from = header(&state, "spaces");
    let bar = state.layout_edit.as_ref().expect("editing").hits.bar;
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (from.x + 2, from.y),
    );
    mouse(
        &mut state,
        MouseEventKind::Drag(MouseButton::Left),
        (bar.x + 5, bar.y),
    );
    mouse(
        &mut state,
        MouseEventKind::Up(MouseButton::Left),
        (bar.x + 5, bar.y),
    );
    assert!(state.layout_edit.as_ref().expect("editing").held.is_none());
    let main = slot(&state, BuiltinView::Main);
    mouse(
        &mut state,
        MouseEventKind::Up(MouseButton::Left),
        (main.right() - 1, main.y + 2),
    );
    assert_eq!(file(&dir), MINE);
}

#[test]
fn text_and_pastes_while_editing_reach_no_pane_and_a_typed_u_undoes() {
    let (mut state, dir) = editing("text");
    let close = state.layout_edit.as_ref().expect("editing").hits.closes[0].0;
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (close.x + 1, close.y),
    );
    assert_ne!(file(&dir), MINE);
    let outcome = state.handle_raw_events(vec![
        RawInputEvent::Paste("echo hi".into()),
        RawInputEvent::Text(crate::input::TextCommit::new("x")),
    ]);
    assert!(outcome.requests.is_empty());
    state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "u",
    ))]);
    assert_eq!(file(&dir), MINE);
}

#[test]
fn a_part_held_when_the_file_changes_is_let_go() {
    let (mut state, dir) = editing("held-undo");
    let close = state.layout_edit.as_ref().expect("editing").hits.closes[0].0;
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (close.x + 1, close.y),
    );
    state.set_pane_surface(crate::client::shell::tests::surface());
    compose(&mut state);
    let from = header(&state, "main");
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        (from.x + 2, from.y),
    );
    press(&mut state, KeyCode::Char('u'), KeyModifiers::NONE);
    assert!(state.layout_edit.as_ref().expect("editing").held.is_none());
    assert_eq!(file(&dir), MINE);
}

#[test]
fn a_one_row_part_at_the_bottom_keeps_its_header_above_the_bar() {
    let dir = layouts_dir("bottom-row");
    std::fs::write(
        dir.join("mine.toml"),
        r#"[root]
type = "column"
children = [
  { view = "builtin:main" },
  { view = "builtin:status", size = { cells = 1 } },
]
"#,
    )
    .expect("mine");
    let mut state = shell_on("mine", &dir);
    state.begin_layout_edit_in(&dir, &mut ClientShellInput::default());
    state.set_pane_surface(crate::client::shell::tests::surface());
    compose(&mut state);
    let bar = state.layout_edit.as_ref().expect("editing").hits.bar;
    let status = header(&state, "status");
    assert!(status.y < bar.y);
}

#[test]
fn the_close_of_a_narrow_part_stays_inside_it() {
    let dir = layouts_dir("narrow-part");
    std::fs::write(
        dir.join("mine.toml"),
        r#"[root]
type = "row"
children = [
  { view = "builtin:spaces", size = { cells = 30 } },
  { view = "ex.notes", size = { cells = 2 } },
  { view = "builtin:main" },
]
"#,
    )
    .expect("mine");
    let mut state = shell_on("mine", &dir);
    state.begin_layout_edit_in(&dir, &mut ClientShellInput::default());
    compose(&mut state);
    let closes = state
        .layout_edit
        .as_ref()
        .expect("editing")
        .hits
        .closes
        .clone();
    let headers = state
        .layout_edit
        .as_ref()
        .expect("editing")
        .hits
        .headers
        .clone();
    for ((close, _), (header, _, _)) in closes.iter().zip(&headers) {
        assert!(close.x >= header.x && close.right() <= header.right());
    }
}

#[test]
fn panes_get_the_bar_row_back_when_another_layout_ends_the_edit() {
    let dir = layouts_dir("row-back");
    let same = "[root]\ntype = \"column\"\nchildren = [\n  { view = \"builtin:main\" },\n]\n";
    std::fs::write(dir.join("mine.toml"), same).expect("mine");
    std::fs::write(dir.join("twin.toml"), same).expect("twin");
    let mut state = shell_on("mine", &dir);
    state.begin_layout_edit_in(&dir, &mut ClientShellInput::default());
    state.set_pane_surface(crate::client::shell::tests::surface());
    compose(&mut state);
    let mut outcome = ClientShellInput::default();
    state.run_layout_command(
        &crate::screen_layout::model::Command::Layout("twin".into()),
        &mut outcome,
    );
    assert!(state.layout_edit.is_none());
    assert!(outcome.resize);
}
