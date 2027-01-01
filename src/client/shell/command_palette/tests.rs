use crossterm::event::{KeyModifiers, MouseEvent};

use super::*;
use crate::input::{TerminalKey, TextCommit};
use crate::raw_input::RawInputEvent;

fn shell() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(crate::client::shell::tests::snapshot()));
    state.set_pane_surface(crate::client::shell::tests::surface());
    state
}

fn press(state: &mut ClientShellState, code: KeyCode, modifiers: KeyModifiers) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(code, modifiers))])
}

fn type_text(state: &mut ClientShellState, text: &str) {
    state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(text))]);
}

/// The launcher as its default key opens it.
fn launcher() -> ClientShellState {
    let mut state = shell();
    press(&mut state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    press(&mut state, KeyCode::Char(':'), KeyModifiers::NONE);
    state
}

fn palette(state: &ClientShellState) -> &ClientCommandPaletteOverlay {
    match state.overlay.as_ref() {
        Some(ClientShellOverlay::CommandPalette(palette)) => palette,
        other => panic!("no launcher: {other:?}"),
    }
}

fn selected_label(state: &ClientShellState) -> String {
    let palette = palette(state);
    let index = palette.selected_entry_index().expect("a row selected");
    palette.entries[index].label.clone()
}

#[test]
fn prefix_then_colon_opens_the_launcher_ready_for_typing() {
    let state = launcher();

    assert!(palette(&state).search_focused);
}

#[test]
fn a_colon_that_arrives_with_shift_opens_the_launcher_too() {
    let mut state = shell();
    press(&mut state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    press(&mut state, KeyCode::Char(':'), KeyModifiers::SHIFT);

    assert!(palette(&state).search_focused);
}

#[test]
fn the_launcher_lists_the_actions_with_their_keys_and_the_layouts() {
    let state = launcher();
    let entries = &palette(&state).entries;

    let new_tab = entries
        .iter()
        .find(|entry| entry.label == "New tab")
        .expect("new tab listed");
    assert_eq!(new_tab.key, "prefix+c");
    assert!(entries
        .iter()
        .any(|entry| entry.run == PaletteRun::Layout("herdr.focus".into())));
    assert!(entries
        .iter()
        .any(|entry| entry.run == PaletteRun::CopyLayout));
    assert!(
        !entries.iter().any(|entry| matches!(
            entry.run,
            PaletteRun::Menu(ClientGlobalMenuAction::Binding(A::CommandPalette))
        )),
        "the launcher does not list itself"
    );
}

#[test]
fn every_typed_word_narrows_the_rows_and_enter_runs_the_first() {
    let mut state = launcher();

    type_text(&mut state, "layout focus");
    assert_eq!(selected_label(&state), "Layout: Focus");
    press(&mut state, KeyCode::Enter, KeyModifiers::NONE);

    assert!(state.overlay.is_none());
    assert_eq!(state.chosen_layout_name(), "herdr.focus");
}

#[test]
fn arrows_move_through_the_filtered_rows_only() {
    let mut state = launcher();
    type_text(&mut state, "pane");
    let first = selected_label(&state);

    press(&mut state, KeyCode::Down, KeyModifiers::NONE);

    let second = selected_label(&state);
    assert_ne!(first, second);
    assert!(second.to_lowercase().contains("pane"), "{second}");
}

#[test]
fn enter_with_no_match_runs_nothing_and_escape_closes() {
    let mut state = launcher();
    type_text(&mut state, "zzzz nothing");

    let outcome = press(&mut state, KeyCode::Enter, KeyModifiers::NONE);
    assert!(outcome.actions.is_empty() && outcome.requests.is_empty());
    assert!(state.overlay.is_some());

    press(&mut state, KeyCode::Esc, KeyModifiers::NONE);
    assert!(state.overlay.is_none());
}

#[test]
fn the_goto_row_opens_the_goto_picker() {
    let mut state = launcher();
    type_text(&mut state, "goto picker");

    press(&mut state, KeyCode::Enter, KeyModifiers::NONE);

    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Navigator(_))
    ));
}

#[test]
fn a_click_on_a_row_runs_it() {
    let mut state = launcher();
    type_text(&mut state, "layout");
    state.compose(120, 32).expect("composed launcher");
    let (rect, _) = state
        .hits
        .worktree_rows
        .iter()
        .copied()
        .find(|(_, index)| {
            palette(&state).entries[*index].run == PaletteRun::Layout("herdr.right".into())
        })
        .expect("right layout row drawn");

    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x + 1,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    })]);

    assert!(state.overlay.is_none());
    assert_eq!(state.chosen_layout_name(), "herdr.right");
}

/// What a key does to a fresh shell, for comparing with the launcher.
fn effect(state: &ClientShellState, outcome: &ClientShellInput) -> String {
    format!(
        "{:?} {:?} {:?} {:?}",
        outcome.requests,
        outcome.actions,
        state.overlay.as_ref().map(ClientShellOverlay::kind),
        state.mode
    )
}

#[test]
fn a_row_does_what_its_key_does() {
    for (typed, code) in [
        ("new tab", KeyCode::Char('c')),
        ("copy mode", KeyCode::Char('[')),
    ] {
        let mut by_key = shell();
        press(&mut by_key, KeyCode::Char('b'), KeyModifiers::CONTROL);
        let keyed = press(&mut by_key, code, KeyModifiers::NONE);

        let mut by_row = launcher();
        type_text(&mut by_row, typed);
        let ran = press(&mut by_row, KeyCode::Enter, KeyModifiers::NONE);

        assert_eq!(effect(&by_row, &ran), effect(&by_key, &keyed), "{typed}");
    }
}

#[test]
fn every_action_is_listed_or_left_out_on_purpose() {
    let state = launcher();
    let listed: Vec<A> = palette(&state)
        .entries
        .iter()
        .filter_map(|entry| match entry.run {
            PaletteRun::Menu(ClientGlobalMenuAction::Binding(action)) => Some(action),
            _ => None,
        })
        .collect();
    let every = [
        A::NewWorkspace,
        A::NewWorktree,
        A::OpenWorktree,
        A::RemoveWorktree,
        A::OpenSshWorkspace,
        A::OpenContainerWorkspace,
        A::OpenFiles,
        A::AskAi,
        A::CheckAssumptions,
        A::RunChecks,
        A::CheckResults,
        A::AgentSessions,
        A::Memo,
        A::RecordPane,
        A::RenameWorkspace,
        A::CloseWorkspace,
        A::SwitchWorkspace(0),
        A::SwitchTab(0),
        A::FocusAgent(0),
        A::WorkspacePicker,
        A::PreviousWorkspace,
        A::NextWorkspace,
        A::PreviousAgent,
        A::NextAgent,
        A::NewTab,
        A::RenameTab,
        A::PreviousTab,
        A::NextTab,
        A::MoveTabPrevious,
        A::MoveTabNext,
        A::CloseTab,
        A::RenamePane,
        A::FocusPaneLeft,
        A::FocusPaneDown,
        A::FocusPaneUp,
        A::FocusPaneRight,
        A::SwapPaneLeft,
        A::SwapPaneDown,
        A::SwapPaneUp,
        A::SwapPaneRight,
        A::SplitVertical,
        A::SplitHorizontal,
        A::ClosePane,
        A::EditScrollback,
        A::ClearPane,
        A::CopyMode,
        A::Zoom,
        A::EnterResizeMode,
        A::ResizePaneLeft,
        A::ResizePaneDown,
        A::ResizePaneUp,
        A::ResizePaneRight,
        A::ToggleSidebar,
        A::CyclePaneNext,
        A::CyclePanePrevious,
        A::LastPane,
        A::Help,
        A::Settings,
        A::ReloadConfig,
        A::OpenNotificationTarget,
        A::Detach,
        A::OpenNavigator,
        A::CommandPalette,
    ];
    for action in every {
        // A new action fails to compile here until it is placed.
        let left_out = match action {
            // Numbered, or a step of resize mode, which has its own row.
            A::SwitchWorkspace(_)
            | A::SwitchTab(_)
            | A::FocusAgent(_)
            | A::ResizePaneLeft
            | A::ResizePaneDown
            | A::ResizePaneUp
            | A::ResizePaneRight
            // The launcher itself.
            | A::CommandPalette => true,
            A::NewWorkspace | A::NewWorktree | A::OpenWorktree | A::RemoveWorktree
            | A::OpenSshWorkspace | A::OpenContainerWorkspace | A::OpenFiles | A::AskAi
            | A::CheckAssumptions
            | A::RunChecks
            | A::CheckResults
            | A::AgentSessions | A::Memo | A::RecordPane | A::RenameWorkspace | A::CloseWorkspace
            | A::WorkspacePicker | A::PreviousWorkspace | A::NextWorkspace | A::PreviousAgent
            | A::NextAgent | A::NewTab | A::RenameTab | A::PreviousTab | A::NextTab
            | A::MoveTabPrevious | A::MoveTabNext | A::CloseTab | A::RenamePane
            | A::FocusPaneLeft | A::FocusPaneDown | A::FocusPaneUp | A::FocusPaneRight
            | A::SwapPaneLeft | A::SwapPaneDown | A::SwapPaneUp | A::SwapPaneRight
            | A::SplitVertical | A::SplitHorizontal | A::ClosePane | A::EditScrollback
            | A::ClearPane | A::CopyMode | A::Zoom | A::EnterResizeMode | A::ToggleSidebar
            | A::CyclePaneNext | A::CyclePanePrevious | A::LastPane | A::Help | A::Settings
            | A::ReloadConfig | A::OpenNotificationTarget | A::Detach | A::OpenNavigator => {
                false
            }
        };
        assert_eq!(listed.contains(&action), !left_out, "{action:?}");
    }
}

#[test]
fn layouts_read_after_the_launcher_opened_join_its_list_and_keep_the_selection() {
    let dir = std::env::temp_dir().join(format!(
        "herdr-launcher-layouts-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(
        dir.join("mine.toml"),
        "title = \"Mine\"\n[root]\nview = \"builtin:main\"\n",
    )
    .expect("layout");
    let mut state = launcher();
    type_text(&mut state, "layout");
    press(&mut state, KeyCode::Down, KeyModifiers::NONE);
    let selected = selected_label(&state);
    assert!(!palette(&state)
        .entries
        .iter()
        .any(|entry| entry.label == "Layout: Mine"));

    assert!(!state.layout_store.scan(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
    state.refresh_layout_list();

    assert!(palette(&state)
        .entries
        .iter()
        .any(|entry| entry.label == "Layout: Mine"));
    assert_eq!(selected_label(&state), selected);
    assert!(palette(&state).query.as_str() == "layout");
}
