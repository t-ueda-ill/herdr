//! The command launcher: every action, menu entry and layout in one list,
//! filtered as typed, as herdr-gpui's palette does. Agents and terminals
//! stay with the goto picker, which lists them with their state.
use crossterm::event::{MouseButton, MouseEventKind};

use super::global_menu::ClientGlobalMenuAction;
use super::*;
use crate::input::KeybindAction as A;

/// What a launcher row runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PaletteRun {
    Menu(ClientGlobalMenuAction),
    Layout(String),
    CopyLayout,
    EditLayout,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PaletteEntry {
    pub(super) label: String,
    /// The key that runs it, or empty.
    pub(super) key: String,
    pub(super) run: PaletteRun,
}

#[derive(Debug)]
pub(super) struct ClientCommandPaletteOverlay {
    pub(super) entries: Vec<PaletteEntry>,
    pub(super) selected: usize,
    pub(super) query: TextEditor,
    pub(super) search_focused: bool,
}

impl ClientCommandPaletteOverlay {
    /// Rows whose label and key hold every word typed.
    pub(super) fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                let text = format!("{} {}", entry.label, entry.key).to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .map(|(index, _)| index)
            .collect()
    }

    pub(super) fn selected_entry_index(&self) -> Option<usize> {
        let filtered = self.filtered_indices();
        filtered
            .contains(&self.selected)
            .then_some(self.selected)
            .or_else(|| filtered.first().copied())
    }
}

/// The actions the launcher lists, with the label it gives each. Why its
/// own labels: the help screen's are terse column entries, and here a row
/// is read alone.
fn actions(keybinds: &crate::config::Keybinds) -> Vec<(&'static str, A, String)> {
    let label = |bindings: &crate::config::ActionKeybinds| bindings.label().unwrap_or_default();
    vec![
        (
            "Goto picker: agents and terminals",
            A::OpenNavigator,
            label(&keybinds.goto),
        ),
        (
            "Workspace navigation",
            A::WorkspacePicker,
            label(&keybinds.workspace_picker),
        ),
        (
            "New workspace",
            A::NewWorkspace,
            label(&keybinds.new_workspace),
        ),
        (
            "Rename this workspace",
            A::RenameWorkspace,
            label(&keybinds.rename_workspace),
        ),
        (
            "Close this workspace",
            A::CloseWorkspace,
            label(&keybinds.close_workspace),
        ),
        (
            "Previous workspace",
            A::PreviousWorkspace,
            label(&keybinds.previous_workspace),
        ),
        (
            "Next workspace",
            A::NextWorkspace,
            label(&keybinds.next_workspace),
        ),
        (
            "New worktree",
            A::NewWorktree,
            label(&keybinds.new_worktree),
        ),
        (
            "Open a worktree",
            A::OpenWorktree,
            label(&keybinds.open_worktree),
        ),
        (
            "Delete a worktree checkout",
            A::RemoveWorktree,
            label(&keybinds.remove_worktree),
        ),
        (
            "Open an ssh host",
            A::OpenSshWorkspace,
            label(&keybinds.open_ssh_workspace),
        ),
        (
            "Open a container",
            A::OpenContainerWorkspace,
            label(&keybinds.open_container_workspace),
        ),
        ("Open the files", A::OpenFiles, label(&keybinds.open_files)),
        ("Ask AI about the pane", A::AskAi, label(&keybinds.ask_ai)),
        (
            "Check the agent's assumptions",
            A::CheckAssumptions,
            label(&keybinds.check_assumptions),
        ),
        ("Run the checks", A::RunChecks, label(&keybinds.run_checks)),
        (
            "Show the check results",
            A::CheckResults,
            label(&keybinds.check_results),
        ),
        (
            "Agent sessions",
            A::AgentSessions,
            label(&keybinds.agent_sessions),
        ),
        ("Clipboard memo", A::Memo, label(&keybinds.memo)),
        (
            "Record the pane",
            A::RecordPane,
            label(&keybinds.record_pane),
        ),
        (
            "Previous agent",
            A::PreviousAgent,
            label(&keybinds.previous_agent),
        ),
        ("Next agent", A::NextAgent, label(&keybinds.next_agent)),
        ("New tab", A::NewTab, label(&keybinds.new_tab)),
        ("Rename this tab", A::RenameTab, label(&keybinds.rename_tab)),
        (
            "Previous tab",
            A::PreviousTab,
            label(&keybinds.previous_tab),
        ),
        ("Next tab", A::NextTab, label(&keybinds.next_tab)),
        (
            "Move the tab left",
            A::MoveTabPrevious,
            label(&keybinds.move_tab_previous),
        ),
        (
            "Move the tab right",
            A::MoveTabNext,
            label(&keybinds.move_tab_next),
        ),
        ("Close this tab", A::CloseTab, label(&keybinds.close_tab)),
        (
            "Split the pane right",
            A::SplitVertical,
            label(&keybinds.split_vertical),
        ),
        (
            "Split the pane down",
            A::SplitHorizontal,
            label(&keybinds.split_horizontal),
        ),
        ("Close the pane", A::ClosePane, label(&keybinds.close_pane)),
        (
            "Rename the pane",
            A::RenamePane,
            label(&keybinds.rename_pane),
        ),
        ("Zoom the pane, or back", A::Zoom, label(&keybinds.zoom)),
        (
            "Focus the pane on the left",
            A::FocusPaneLeft,
            label(&keybinds.focus_pane_left),
        ),
        (
            "Focus the pane below",
            A::FocusPaneDown,
            label(&keybinds.focus_pane_down),
        ),
        (
            "Focus the pane above",
            A::FocusPaneUp,
            label(&keybinds.focus_pane_up),
        ),
        (
            "Focus the pane on the right",
            A::FocusPaneRight,
            label(&keybinds.focus_pane_right),
        ),
        (
            "Swap with the pane on the left",
            A::SwapPaneLeft,
            label(&keybinds.swap_pane_left),
        ),
        (
            "Swap with the pane below",
            A::SwapPaneDown,
            label(&keybinds.swap_pane_down),
        ),
        (
            "Swap with the pane above",
            A::SwapPaneUp,
            label(&keybinds.swap_pane_up),
        ),
        (
            "Swap with the pane on the right",
            A::SwapPaneRight,
            label(&keybinds.swap_pane_right),
        ),
        (
            "Next pane",
            A::CyclePaneNext,
            label(&keybinds.cycle_pane_next),
        ),
        (
            "Previous pane",
            A::CyclePanePrevious,
            label(&keybinds.cycle_pane_previous),
        ),
        ("Last pane", A::LastPane, label(&keybinds.last_pane)),
        (
            "Resize panes",
            A::EnterResizeMode,
            label(&keybinds.resize_mode),
        ),
        ("Copy mode", A::CopyMode, label(&keybinds.copy_mode)),
        (
            "Open the scrollback in the editor",
            A::EditScrollback,
            label(&keybinds.edit_scrollback),
        ),
        ("Clear the pane", A::ClearPane, label(&keybinds.clear_pane)),
        (
            "Show or hide the sidebar",
            A::ToggleSidebar,
            label(&keybinds.toggle_sidebar),
        ),
        (
            "Open the notification's target",
            A::OpenNotificationTarget,
            label(&keybinds.open_notification_target),
        ),
        ("Settings", A::Settings, label(&keybinds.settings)),
        ("Keybinds", A::Help, label(&keybinds.help)),
        (
            "Reload the configuration",
            A::ReloadConfig,
            label(&keybinds.reload_config),
        ),
        ("Detach", A::Detach, label(&keybinds.detach)),
    ]
}

impl ClientShellState {
    /// The launcher's rows: the actions, the menu's own entries, then the
    /// layouts.
    pub(super) fn palette_entries(&self) -> Vec<PaletteEntry> {
        let mut entries: Vec<PaletteEntry> = actions(&self.config.keybinds.keybinds)
            .into_iter()
            .map(|(label, action, key)| PaletteEntry {
                label: label.into(),
                key,
                run: PaletteRun::Menu(ClientGlobalMenuAction::Binding(action)),
            })
            .collect();
        entries.push(PaletteEntry {
            label: "Previews".into(),
            key: String::new(),
            run: PaletteRun::Menu(ClientGlobalMenuAction::Previews),
        });
        if self.snapshot.as_deref().is_some_and(|snapshot| {
            snapshot.update_available.is_some() || snapshot.latest_release_notes_available
        }) {
            entries.push(PaletteEntry {
                label: "What's new".into(),
                key: String::new(),
                run: PaletteRun::Menu(ClientGlobalMenuAction::WhatsNew),
            });
        }
        let shown = self.chosen_layout_name();
        for choice in self.layout_store.choices() {
            let label = if choice.name == shown {
                format!("Layout: {} (shown)", choice.title)
            } else {
                format!("Layout: {}", choice.title)
            };
            entries.push(PaletteEntry {
                label,
                key: String::new(),
                run: PaletteRun::Layout(choice.name),
            });
        }
        entries.push(PaletteEntry {
            label: "Layout: copy the shown one to edit".into(),
            key: String::new(),
            run: PaletteRun::CopyLayout,
        });
        entries.push(PaletteEntry {
            label: "Layout: edit the shown one on screen".into(),
            key: String::new(),
            run: PaletteRun::EditLayout,
        });
        entries
    }

    pub(super) fn open_command_palette(&mut self) {
        // Why: the plugins' layouts are read only once a list wants them.
        if !self.layout_plugins.wanted {
            self.layout_plugins.wanted = true;
            self.layouts_scanned_at = None;
        }
        self.overlay = Some(ClientShellOverlay::CommandPalette(
            ClientCommandPaletteOverlay {
                entries: self.palette_entries(),
                selected: 0,
                query: TextEditor::default(),
                // Why focused: the launcher is for typing what to run.
                search_focused: true,
            },
        ));
    }

    /// Lists the layouts again in an open launcher, keeping what is typed
    /// and the selected row. Why: opening it starts reading the files and
    /// plugins, which answer after it is drawn.
    pub(super) fn refresh_command_palette(&mut self) {
        if !matches!(self.overlay, Some(ClientShellOverlay::CommandPalette(_))) {
            return;
        }
        let entries = self.palette_entries();
        let Some(ClientShellOverlay::CommandPalette(palette)) = self.overlay.as_mut() else {
            return;
        };
        let selected = palette
            .entries
            .get(palette.selected)
            .map(|entry| entry.run.clone());
        palette.selected = selected
            .and_then(|run| entries.iter().position(|entry| entry.run == run))
            .unwrap_or(0);
        palette.entries = entries;
    }

    pub(super) fn move_palette_selection(&mut self, delta: isize) {
        let Some(ClientShellOverlay::CommandPalette(palette)) = self.overlay.as_mut() else {
            return;
        };
        let filtered = palette.filtered_indices();
        if filtered.is_empty() {
            palette.selected = 0;
            return;
        }
        let current = filtered
            .iter()
            .position(|index| *index == palette.selected)
            .unwrap_or(0);
        let next = (current as isize + delta).clamp(0, filtered.len() as isize - 1) as usize;
        palette.selected = filtered[next];
    }

    /// Closes the launcher and runs its selected row.
    pub(super) fn submit_palette(&mut self, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        let run = match self.overlay.as_ref() {
            Some(ClientShellOverlay::CommandPalette(palette)) => palette
                .selected_entry_index()
                .and_then(|index| palette.entries.get(index))
                .map(|entry| entry.run.clone()),
            _ => return,
        };
        let Some(run) = run else {
            return;
        };
        self.overlay = None;
        match run {
            PaletteRun::Menu(ClientGlobalMenuAction::Binding(action)) => {
                self.record_binding(crate::input::KeybindMatch::Action(action), outcome)
            }
            PaletteRun::Menu(ClientGlobalMenuAction::WhatsNew) => self.open_release_notes(),
            PaletteRun::Menu(ClientGlobalMenuAction::Previews) => self.open_previews(outcome),
            PaletteRun::Menu(ClientGlobalMenuAction::Layouts) => self.open_layout_list((1, 1)),
            PaletteRun::Layout(name) => self
                .run_layout_command(&crate::screen_layout::model::Command::Layout(name), outcome),
            PaletteRun::CopyLayout => self.copy_layout(outcome),
            PaletteRun::EditLayout => self.begin_layout_edit(outcome),
        }
    }

    pub(super) fn insert_palette_text(&mut self, text: &str) -> bool {
        let Some(ClientShellOverlay::CommandPalette(palette)) = self.overlay.as_mut() else {
            return false;
        };
        if !palette.search_focused {
            return false;
        }
        if palette.query.insert(text) {
            if let Some(first) = palette.filtered_indices().first().copied() {
                palette.selected = first;
            }
        }
        true
    }

    pub(super) fn route_palette_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(ClientShellOverlay::CommandPalette(palette)) = self.overlay.as_mut() else {
            return false;
        };
        let search_focused = palette.search_focused;
        if search_focused {
            if let Some(content_changed) = palette.query.handle_key(key) {
                if content_changed {
                    if let Some(first) = palette.filtered_indices().first().copied() {
                        palette.selected = first;
                    }
                }
                outcome.repaint = true;
                return true;
            }
        }
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        match code {
            KeyCode::Esc => self.overlay = None,
            KeyCode::Enter => self.submit_palette(outcome),
            KeyCode::Up => self.move_palette_selection(-1),
            KeyCode::Down => self.move_palette_selection(1),
            KeyCode::Char('n' | 'p') if modifiers == crossterm::event::KeyModifiers::CONTROL => {
                self.move_palette_selection(if code == KeyCode::Char('n') { 1 } else { -1 });
            }
            KeyCode::Char('/') if !search_focused => palette.search_focused = true,
            _ => {}
        }
        outcome.repaint = true;
        true
    }

    /// Mouse on the launcher: a row runs, the wheel moves the selection.
    pub(super) fn route_palette_mouse(
        &mut self,
        kind: MouseEventKind,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !matches!(self.overlay, Some(ClientShellOverlay::CommandPalette(_))) {
            return false;
        }
        match kind {
            MouseEventKind::ScrollUp => self.move_palette_selection(-1),
            MouseEventKind::ScrollDown => self.move_palette_selection(1),
            MouseEventKind::Down(MouseButton::Left) => {
                if super::contains(self.hits.overlay_cancel, point) {
                    self.overlay = None;
                } else if super::contains(self.hits.overlay_primary, point) {
                    self.submit_palette(outcome);
                    return true;
                } else if super::contains(self.hits.worktree_search, point) {
                    if let Some(ClientShellOverlay::CommandPalette(palette)) = self.overlay.as_mut()
                    {
                        palette.search_focused = true;
                    }
                } else if let Some((_, index)) = self
                    .hits
                    .worktree_rows
                    .iter()
                    .find(|(rect, _)| super::contains(*rect, point))
                    .copied()
                {
                    // Why one click runs it: the goto picker does the same,
                    // and the first row is selected before any click.
                    if let Some(ClientShellOverlay::CommandPalette(palette)) = self.overlay.as_mut()
                    {
                        palette.selected = index;
                    }
                    self.submit_palette(outcome);
                    return true;
                }
            }
            _ => return true,
        }
        outcome.repaint = true;
        true
    }
}

#[cfg(test)]
mod tests;
