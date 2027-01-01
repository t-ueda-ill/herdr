use crossterm::event::KeyCode;

use crate::config::{CustomCommandKeybind, Keybinds};

use super::TerminalKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeybindDispatch {
    Direct,
    Prefix,
}

#[derive(Debug, Clone)]
pub(crate) enum KeybindMatch {
    Action(KeybindAction),
    Command(CustomCommandKeybind),
}

/// A built-in action a key binding names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeybindAction {
    NewWorkspace,
    NewWorktree,
    OpenWorktree,
    RemoveWorktree,
    OpenSshWorkspace,
    OpenContainerWorkspace,
    OpenFiles,
    AskAi,
    CheckAssumptions,
    RunChecks,
    CheckResults,
    AgentSessions,
    Memo,
    RecordPane,
    RenameWorkspace,
    CloseWorkspace,
    SwitchWorkspace(usize),
    SwitchTab(usize),
    FocusAgent(usize),
    WorkspacePicker,
    PreviousWorkspace,
    NextWorkspace,
    PreviousAgent,
    NextAgent,
    NewTab,
    RenameTab,
    PreviousTab,
    NextTab,
    MoveTabPrevious,
    MoveTabNext,
    CloseTab,
    RenamePane,
    FocusPaneLeft,
    FocusPaneDown,
    FocusPaneUp,
    FocusPaneRight,
    SwapPaneLeft,
    SwapPaneDown,
    SwapPaneUp,
    SwapPaneRight,
    SplitVertical,
    SplitHorizontal,
    ClosePane,
    EditScrollback,
    ClearPane,
    CopyMode,
    Zoom,
    EnterResizeMode,
    ResizePaneLeft,
    ResizePaneDown,
    ResizePaneUp,
    ResizePaneRight,
    ToggleSidebar,
    CyclePaneNext,
    CyclePanePrevious,
    LastPane,
    Help,
    Settings,
    ReloadConfig,
    OpenNotificationTarget,
    Detach,
    OpenNavigator,
    CommandPalette,
}

pub(crate) fn resolve_direct_binding(
    keybinds: &Keybinds,
    key: &TerminalKey,
) -> Option<KeybindMatch> {
    resolve_exact_binding(keybinds, key, KeybindDispatch::Direct)
}

pub(crate) fn resolve_prefix_binding(
    keybinds: &Keybinds,
    key: &TerminalKey,
) -> Option<KeybindMatch> {
    resolve_exact_binding(keybinds, key, KeybindDispatch::Prefix).or_else(|| {
        generated_character_key(key).and_then(|generated_key| {
            resolve_exact_binding(keybinds, &generated_key, KeybindDispatch::Prefix)
        })
    })
}

pub(crate) fn resolve_non_indexed_action(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<KeybindAction> {
    for (bindings, action) in [
        (&keybinds.help, KeybindAction::Help),
        (&keybinds.settings, KeybindAction::Settings),
        (&keybinds.workspace_picker, KeybindAction::WorkspacePicker),
        (&keybinds.new_workspace, KeybindAction::NewWorkspace),
        (&keybinds.new_worktree, KeybindAction::NewWorktree),
        (&keybinds.open_worktree, KeybindAction::OpenWorktree),
        (&keybinds.remove_worktree, KeybindAction::RemoveWorktree),
        (
            &keybinds.open_ssh_workspace,
            KeybindAction::OpenSshWorkspace,
        ),
        (&keybinds.ask_ai, KeybindAction::AskAi),
        (&keybinds.check_assumptions, KeybindAction::CheckAssumptions),
        (&keybinds.run_checks, KeybindAction::RunChecks),
        (&keybinds.check_results, KeybindAction::CheckResults),
        (&keybinds.agent_sessions, KeybindAction::AgentSessions),
        (&keybinds.memo, KeybindAction::Memo),
        (&keybinds.record_pane, KeybindAction::RecordPane),
        (
            &keybinds.open_container_workspace,
            KeybindAction::OpenContainerWorkspace,
        ),
        (&keybinds.open_files, KeybindAction::OpenFiles),
        (&keybinds.rename_workspace, KeybindAction::RenameWorkspace),
        (&keybinds.close_workspace, KeybindAction::CloseWorkspace),
        (
            &keybinds.previous_workspace,
            KeybindAction::PreviousWorkspace,
        ),
        (&keybinds.next_workspace, KeybindAction::NextWorkspace),
        (&keybinds.previous_agent, KeybindAction::PreviousAgent),
        (&keybinds.next_agent, KeybindAction::NextAgent),
        (&keybinds.new_tab, KeybindAction::NewTab),
        (&keybinds.rename_tab, KeybindAction::RenameTab),
        (&keybinds.previous_tab, KeybindAction::PreviousTab),
        (&keybinds.next_tab, KeybindAction::NextTab),
        (&keybinds.move_tab_previous, KeybindAction::MoveTabPrevious),
        (&keybinds.move_tab_next, KeybindAction::MoveTabNext),
        (&keybinds.close_tab, KeybindAction::CloseTab),
        (&keybinds.rename_pane, KeybindAction::RenamePane),
        (&keybinds.edit_scrollback, KeybindAction::EditScrollback),
        (&keybinds.clear_pane, KeybindAction::ClearPane),
        (&keybinds.copy_mode, KeybindAction::CopyMode),
        (&keybinds.focus_pane_left, KeybindAction::FocusPaneLeft),
        (&keybinds.focus_pane_down, KeybindAction::FocusPaneDown),
        (&keybinds.focus_pane_up, KeybindAction::FocusPaneUp),
        (&keybinds.focus_pane_right, KeybindAction::FocusPaneRight),
        (&keybinds.swap_pane_left, KeybindAction::SwapPaneLeft),
        (&keybinds.swap_pane_down, KeybindAction::SwapPaneDown),
        (&keybinds.swap_pane_up, KeybindAction::SwapPaneUp),
        (&keybinds.swap_pane_right, KeybindAction::SwapPaneRight),
        (&keybinds.last_pane, KeybindAction::LastPane),
        (&keybinds.cycle_pane_next, KeybindAction::CyclePaneNext),
        (
            &keybinds.cycle_pane_previous,
            KeybindAction::CyclePanePrevious,
        ),
        (&keybinds.split_vertical, KeybindAction::SplitVertical),
        (&keybinds.split_horizontal, KeybindAction::SplitHorizontal),
        (&keybinds.close_pane, KeybindAction::ClosePane),
        (&keybinds.zoom, KeybindAction::Zoom),
        (&keybinds.resize_mode, KeybindAction::EnterResizeMode),
        (&keybinds.resize_pane_left, KeybindAction::ResizePaneLeft),
        (&keybinds.resize_pane_down, KeybindAction::ResizePaneDown),
        (&keybinds.resize_pane_up, KeybindAction::ResizePaneUp),
        (&keybinds.resize_pane_right, KeybindAction::ResizePaneRight),
        (&keybinds.toggle_sidebar, KeybindAction::ToggleSidebar),
        (&keybinds.reload_config, KeybindAction::ReloadConfig),
        (
            &keybinds.open_notification_target,
            KeybindAction::OpenNotificationTarget,
        ),
        (&keybinds.detach, KeybindAction::Detach),
        (&keybinds.goto, KeybindAction::OpenNavigator),
        (&keybinds.command_palette, KeybindAction::CommandPalette),
    ] {
        if action_matches(bindings, key, dispatch) {
            return Some(action);
        }
    }
    None
}

pub(crate) fn resolve_custom_command(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<CustomCommandKeybind> {
    keybinds
        .custom_commands
        .iter()
        .find(|binding| match dispatch {
            KeybindDispatch::Direct => binding.bindings.matches_direct_key(key),
            KeybindDispatch::Prefix => binding.bindings.matches_prefix_key(key),
        })
        .cloned()
}

pub(crate) fn resolve_indexed_action(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<KeybindAction> {
    let actual_modifiers = crate::config::normalize_key_combo((key.code, key.modifiers)).1;

    for exact_modifiers in [true, false] {
        let trigger_matches = |binding: &crate::config::IndexedKeybind| {
            let dispatch_matches = match dispatch {
                KeybindDispatch::Direct => binding.trigger.is_direct(),
                KeybindDispatch::Prefix => binding.trigger.is_prefix(),
            };
            let expected_modifiers = crate::config::normalize_key_combo(binding.trigger.combo()).1;
            dispatch_matches && (actual_modifiers == expected_modifiers) == exact_modifiers
        };

        for binding in &keybinds.switch_tab {
            if trigger_matches(binding) {
                if let Some(index) = binding.matched_index(key) {
                    return Some(KeybindAction::SwitchTab(index));
                }
            }
        }
        for binding in &keybinds.switch_workspace {
            if trigger_matches(binding) {
                if let Some(index) = binding.matched_index(key) {
                    return Some(KeybindAction::SwitchWorkspace(index));
                }
            }
        }
        for binding in &keybinds.focus_agent {
            if trigger_matches(binding) {
                if let Some(index) = binding.matched_index(key) {
                    return Some(KeybindAction::FocusAgent(index));
                }
            }
        }
    }

    None
}

fn resolve_exact_binding(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<KeybindMatch> {
    resolve_non_indexed_action(keybinds, key, dispatch)
        .map(KeybindMatch::Action)
        .or_else(|| resolve_custom_command(keybinds, key, dispatch).map(KeybindMatch::Command))
        .or_else(|| resolve_indexed_action(keybinds, key, dispatch).map(KeybindMatch::Action))
}

fn generated_character_key(key: &TerminalKey) -> Option<TerminalKey> {
    let mut characters = key.generated_text.as_deref()?.chars();
    let character = characters.next()?;
    if character.is_control() || characters.next().is_some() {
        return None;
    }
    Some(TerminalKey::new(
        KeyCode::Char(character),
        crossterm::event::KeyModifiers::empty(),
    ))
}

fn action_matches(
    bindings: &crate::config::ActionKeybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> bool {
    match dispatch {
        KeybindDispatch::Direct => bindings.matches_direct_key(key),
        KeybindDispatch::Prefix => bindings.matches_prefix_key(key),
    }
}

/// A key as a desktop window reports it, for clients that are not
/// terminals: the key's name (`a`, `enter`, `left`, `f5`, `space`), the
/// text it types, and its modifiers.
#[derive(Debug, Clone, Copy, Default)]
pub struct PressedKey<'a> {
    pub key: &'a str,
    pub key_char: Option<&'a str>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
}

impl PressedKey<'_> {
    fn terminal_key(&self) -> Option<TerminalKey> {
        use crossterm::event::KeyModifiers;
        let code = match self.key {
            "enter" => KeyCode::Enter,
            "backspace" => KeyCode::Backspace,
            "tab" if self.shift => KeyCode::BackTab,
            "tab" => KeyCode::Tab,
            "escape" => KeyCode::Esc,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" => KeyCode::PageUp,
            "pagedown" => KeyCode::PageDown,
            "delete" => KeyCode::Delete,
            "insert" => KeyCode::Insert,
            "space" => KeyCode::Char(' '),
            name => {
                let mut chars = name.chars();
                match (chars.next(), chars.next()) {
                    (Some(character), None) => KeyCode::Char(character),
                    _ => {
                        let number = name.strip_prefix('f')?.parse::<u8>().ok()?;
                        KeyCode::F(number)
                    }
                }
            }
        };
        let mut modifiers = KeyModifiers::empty();
        modifiers.set(KeyModifiers::CONTROL, self.ctrl);
        modifiers.set(KeyModifiers::ALT, self.alt);
        modifiers.set(KeyModifiers::SHIFT, self.shift);
        modifiers.set(KeyModifiers::SUPER, self.platform);
        let mut key = TerminalKey::new(code, modifiers);
        key.generated_text = self.key_char.map(str::to_owned);
        Some(key)
    }
}

fn keybinds_of_profile(profile: Option<&str>) -> Keybinds {
    profile
        .and_then(|profile| crate::config::keybindings_from_profile_toml(profile).ok())
        .map(|live| live.keybinds)
        .unwrap_or_default()
}

/// The built-in action a key pressed after the prefix runs under the
/// server's published key profile, before custom commands are tried.
/// Indexed actions (`prefix+1..9`) come from [`prefix_indexed_action`],
/// after custom commands, as the terminal client orders them.
pub fn prefix_action(profile: Option<&str>, pressed: &PressedKey<'_>) -> Option<KeybindAction> {
    let keybinds = keybinds_of_profile(profile);
    let key = pressed.terminal_key()?;
    resolve_non_indexed_action(&keybinds, &key, KeybindDispatch::Prefix).or_else(|| {
        generated_character_key(&key).and_then(|generated| {
            resolve_non_indexed_action(&keybinds, &generated, KeybindDispatch::Prefix)
        })
    })
}

/// The indexed action (switch tab, space or agent by number) a key pressed
/// after the prefix runs.
pub fn prefix_indexed_action(
    profile: Option<&str>,
    pressed: &PressedKey<'_>,
) -> Option<KeybindAction> {
    let keybinds = keybinds_of_profile(profile);
    let key = pressed.terminal_key()?;
    resolve_indexed_action(&keybinds, &key, KeybindDispatch::Prefix)
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;

    fn pressed(key: &str) -> PressedKey<'_> {
        PressedKey {
            key,
            key_char: Some(key),
            ..PressedKey::default()
        }
    }

    #[test]
    fn a_desktop_key_after_the_prefix_finds_the_built_in_action() {
        assert_eq!(
            prefix_action(None, &pressed("c")),
            Some(KeybindAction::NewTab)
        );
        assert_eq!(
            prefix_action(None, &pressed("v")),
            Some(KeybindAction::SplitVertical)
        );
        assert_eq!(
            prefix_action(
                None,
                &PressedKey {
                    key: "n",
                    key_char: Some("N"),
                    shift: true,
                    ..PressedKey::default()
                }
            ),
            Some(KeybindAction::NewWorkspace)
        );
        assert_eq!(
            prefix_action(
                None,
                &PressedKey {
                    key: "/",
                    key_char: Some("?"),
                    shift: true,
                    ..PressedKey::default()
                }
            ),
            Some(KeybindAction::Help),
            "a symbol matches by the text it types"
        );
        assert_eq!(prefix_action(None, &pressed("1")), None);
        assert_eq!(
            prefix_indexed_action(None, &pressed("2")),
            Some(KeybindAction::SwitchTab(1))
        );
        let profile = "[keys]\nnew_tab = \"prefix+t\"\n";
        assert_eq!(
            prefix_action(Some(profile), &pressed("t")),
            Some(KeybindAction::NewTab)
        );
        assert_eq!(prefix_action(Some(profile), &pressed("c")), None);
    }

    #[test]
    fn clear_pane_is_unbound_by_default_and_configurable() {
        assert!(crate::config::Config::default()
            .keybinds()
            .clear_pane
            .bindings
            .is_empty());
        let config: crate::config::Config =
            toml::from_str("[keys]\nclear_pane = [\"super+k\", \"prefix+ctrl+k\"]").unwrap();
        assert!(config.collect_diagnostics().is_empty());
        let keybinds = config.keybinds();
        assert!(matches!(
            resolve_direct_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('k'), KeyModifiers::SUPER)
            ),
            Some(KeybindMatch::Action(KeybindAction::ClearPane))
        ));
        assert!(matches!(
            resolve_prefix_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('k'), KeyModifiers::CONTROL)
            ),
            Some(KeybindMatch::Action(KeybindAction::ClearPane))
        ));
        assert!(matches!(
            resolve_prefix_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('k'), KeyModifiers::SHIFT)
            ),
            Some(KeybindMatch::Action(KeybindAction::SwapPaneUp))
        ));
    }

    #[test]
    fn open_files_is_prefix_f_by_default_and_resolves_once_configured() {
        let default_keybinds = crate::config::Config::default().keybinds();
        assert!(matches!(
            resolve_prefix_binding(
                &default_keybinds,
                &TerminalKey::new(KeyCode::Char('f'), KeyModifiers::empty())
            ),
            Some(KeybindMatch::Action(KeybindAction::OpenFiles))
        ));

        let config: crate::config::Config =
            toml::from_str("[keys]\nopen_files = [\"ctrl+alt+f\", \"prefix+ctrl+f\"]").unwrap();
        assert!(config.collect_diagnostics().is_empty());
        let keybinds = config.keybinds();
        assert!(matches!(
            resolve_direct_binding(
                &keybinds,
                &TerminalKey::new(
                    KeyCode::Char('f'),
                    KeyModifiers::CONTROL | KeyModifiers::ALT
                )
            ),
            Some(KeybindMatch::Action(KeybindAction::OpenFiles))
        ));
        assert!(matches!(
            resolve_prefix_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('f'), KeyModifiers::CONTROL)
            ),
            Some(KeybindMatch::Action(KeybindAction::OpenFiles))
        ));
    }

    #[test]
    fn a_user_command_on_prefix_f_keeps_the_key_without_a_diagnostic() {
        let config: crate::config::Config =
            toml::from_str("[[keys.command]]\nkey = \"prefix+f\"\ncommand = \"echo hi\"\n")
                .unwrap();
        assert!(config.collect_diagnostics().is_empty());
        let keybinds = config.keybinds();
        assert!(keybinds.open_files.bindings.is_empty());
        assert!(matches!(
            resolve_prefix_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('f'), KeyModifiers::empty())
            ),
            Some(KeybindMatch::Command(_))
        ));
    }

    #[test]
    fn one_shared_resolver_handles_direct_prefix_and_indexed_bindings() {
        let keybinds = Keybinds {
            next_tab: crate::config::ActionKeybinds::direct("ctrl+n"),
            ..Keybinds::default()
        };

        let direct = TerminalKey::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert!(matches!(
            resolve_direct_binding(&keybinds, &direct),
            Some(KeybindMatch::Action(KeybindAction::NextTab))
        ));

        let help = TerminalKey::new(KeyCode::Char('?'), KeyModifiers::empty());
        assert!(matches!(
            resolve_prefix_binding(&keybinds, &help),
            Some(KeybindMatch::Action(KeybindAction::Help))
        ));

        let one = TerminalKey::new(KeyCode::Char('1'), KeyModifiers::empty());
        assert!(matches!(
            resolve_prefix_binding(&keybinds, &one),
            Some(KeybindMatch::Action(KeybindAction::SwitchTab(0)))
        ));
    }

    #[test]
    fn prefix_resolution_uses_shared_generated_character_fallback() {
        let keybinds = Keybinds::default();
        let key = TerminalKey::new(KeyCode::Char('/'), KeyModifiers::SHIFT)
            .with_generated_text(Some("?".to_owned()));

        assert!(matches!(
            resolve_prefix_binding(&keybinds, &key),
            Some(KeybindMatch::Action(KeybindAction::Help))
        ));
    }
}
