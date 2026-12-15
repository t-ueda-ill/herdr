//! The command palette: every action, agent and space, filtered as typed.

use super::*;

/// The space's file names while the palette lists files.
#[derive(Clone, Debug)]
pub(super) enum FileIndex {
    Reading,
    Ready {
        /// Where the names are relative to.
        root: String,
        names: Vec<String>,
    },
    /// Why there are none: not a Git work tree, or Git failed.
    Missing(String),
}

impl HerdrApp {
    pub(super) fn open_palette(
        &mut self,
        _: &OpenPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_palette = None;
        self.palette = Some(0);
        self.palette_input.update(cx, |input, cx| {
            input.set_placeholder("Type a command, agent or space", window, cx);
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Opens the palette on the space's files, read from Git's index.
    pub(super) fn open_file_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let method = self.model.snapshot.as_ref().and_then(|snapshot| {
            let workspace = self
                .model
                .files
                .workspace_id
                .clone()
                .or_else(|| snapshot.focused_workspace_id.clone())?;
            Some(requests::index_directory(
                snapshot,
                &workspace,
                self.model.files.root.clone(),
            ))
        });
        let Some(method) = method else {
            return;
        };
        self.open_palette(&OpenPalette, window, cx);
        self.palette_input.update(cx, |input, cx| {
            input.set_placeholder("Type part of a file's path", window, cx)
        });
        self.file_palette = Some(FileIndex::Reading);
        self.request(method, Pending::FileIndex);
    }

    pub(super) fn on_file_index(&mut self, result: ResponseResult, cx: &mut Context<Self>) {
        if self.file_palette.is_none() {
            return;
        }
        let (repo_root, entries, git_error) = match result {
            ResponseResult::DirectoryIndex {
                repo_root,
                entries,
                git_error,
                ..
            } => (repo_root, entries, git_error),
            ResponseResult::PaneDirectoryIndex(index) => {
                (index.repo_root, index.entries, index.git_error)
            }
            _ => (None, Vec::new(), None),
        };
        self.file_palette = Some(match repo_root {
            Some(root) => FileIndex::Ready {
                root,
                names: entries,
            },
            None => FileIndex::Missing(git_error.unwrap_or_else(|| "not a Git work tree".into())),
        });
        cx.notify();
    }

    pub(super) fn palette_matches(&self, cx: &App) -> Vec<crate::model::PaletteEntry> {
        let query = self.palette_input.read(cx).value().to_string();
        if let Some(index) = &self.file_palette {
            let FileIndex::Ready { root, names } = index else {
                return Vec::new();
            };
            return crate::model::file_matches(names, &query, 50)
                .into_iter()
                .map(|name| crate::model::PaletteEntry {
                    label: name.to_owned(),
                    hint: String::new(),
                    command: crate::model::PaletteCommand::FileOpen(format!(
                        "{}/{name}",
                        root.trim_end_matches('/')
                    )),
                })
                .collect();
        }
        let mut entries = crate::model::palette_entries(self.model.snapshot.as_ref());
        let machines = self
            .links
            .iter()
            .enumerate()
            .map(|(index, link)| (index, link.label.clone(), link.snapshot.as_ref()))
            .collect::<Vec<_>>();
        entries.extend(crate::model::machine_palette_entries(
            &machines,
            self.active,
        ));
        entries.extend(crate::model::layout_palette_entries(
            &self.layouts.store.choices(),
            &self.layouts.chosen,
        ));
        crate::model::palette_filter(&query, &entries)
            .into_iter()
            .cloned()
            .collect()
    }

    pub(super) fn run_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.palette.take() else {
            return;
        };
        let matches = self.palette_matches(cx);
        self.file_palette = None;
        let Some(entry) = matches.get(index.min(matches.len().saturating_sub(1))) else {
            cx.notify();
            return;
        };
        self.terminal.update(cx, |terminal, cx| {
            terminal.focus_handle(cx).focus(window, cx)
        });
        self.run_command(entry.command.clone(), window, cx);
    }

    /// Does what a palette entry names, as its key or button would.
    pub(super) fn run_command(
        &mut self,
        command: crate::model::PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::model::PaletteCommand as C;
        let focused_tab = self.model.snapshot.as_ref().and_then(|snapshot| {
            let tab_id = snapshot.focused_tab_id.clone()?;
            let label = snapshot
                .tabs
                .iter()
                .find(|tab| tab.tab_id == tab_id)
                .map(|tab| tab.label.clone())?;
            Some((tab_id, label))
        });
        let focused_space = self.model.snapshot.as_ref().and_then(|snapshot| {
            let workspace_id = snapshot.focused_workspace_id.clone()?;
            let label = snapshot
                .workspaces
                .iter()
                .find(|workspace| workspace.workspace_id == workspace_id)
                .map(|workspace| workspace.label.clone())?;
            Some((workspace_id, label))
        });
        if command.acts_on_terminals() {
            self.model.reveal_terminals();
        }
        let snapshot = self.model.snapshot.clone();
        let focus_tab = |this: &mut Self, tab: Option<String>| {
            if let Some(tab) = tab {
                this.request(requests::focus_tab(&tab), Pending::Ignore);
            }
        };
        let focus_space = |this: &mut Self, space: Option<String>| {
            if let Some(space) = space {
                this.request(requests::focus_workspace(&space), Pending::Ignore);
            }
        };
        let focus_pane = |this: &mut Self, pane: Option<String>| {
            if let Some(pane) = pane {
                this.request(requests::focus_pane(&pane), Pending::Ignore);
            }
        };
        match command {
            C::PreviousTab | C::NextTab => {
                let delta = if command == C::NextTab { 1 } else { -1 };
                focus_tab(
                    self,
                    snapshot
                        .as_ref()
                        .and_then(|s| crate::model::tab_step(s, delta)),
                )
            }
            C::SwitchTab(index) => focus_tab(
                self,
                snapshot
                    .as_ref()
                    .and_then(|s| crate::model::tab_at(s, index)),
            ),
            C::PreviousSpace | C::NextSpace => {
                let delta = if command == C::NextSpace { 1 } else { -1 };
                focus_space(
                    self,
                    snapshot
                        .as_ref()
                        .and_then(|s| crate::model::space_step(s, delta)),
                )
            }
            C::SwitchSpace(index) => focus_space(
                self,
                snapshot
                    .as_ref()
                    .and_then(|s| crate::model::space_at(s, index)),
            ),
            C::CyclePane(forward) => {
                let delta = if forward { 1 } else { -1 };
                focus_pane(
                    self,
                    snapshot
                        .as_ref()
                        .and_then(|s| crate::model::pane_step(s, delta)),
                )
            }
            C::LastPane => focus_pane(self, self.model.previous_pane.clone()),
            C::ToggleLayer => self.toggle_layer(&ToggleLayer, window, cx),
            C::Search => self.focus_search(&FocusSearch, window, cx),
            C::Refresh => self.refresh(&RefreshFiles, window, cx),
            C::NewTab => self.new_tab(&NewTab, window, cx),
            C::SplitRight => self.split_right(&SplitRight, window, cx),
            C::SplitDown => self.split_down(&SplitDown, window, cx),
            C::ClosePane => {
                // Why armed first: choosing the entry already confirms.
                if let Some(pane) = self.focused_pane() {
                    self.close_guard
                        .arm(&format!("pane:{pane}"), std::time::Instant::now());
                }
                self.close_pane(&ClosePane, window, cx)
            }
            C::NewSpace => self.new_space(&NewSpace, window, cx),
            C::ShowDiff => self.toggle_diff(&ShowDiff, window, cx),
            C::Save => self.save(&SaveFile, window, cx),
            C::CloseDocument => self.close_tab(&CloseTab, window, cx),
            C::OpenInEditor => {
                let path = match self.model.main_tab() {
                    MainTab::Document(path) => Some(path),
                    _ => self.model.files.selected.clone(),
                };
                match path {
                    Some(path) => self.open_in_editor(&path, None, cx),
                    None => self.model.status = "select a file to open".into(),
                }
            }
            C::CopySelection => match self.terminal.read(cx).selection_params() {
                Some(params) => {
                    self.request(Method::PaneSelectionRead(params), Pending::CopySelection)
                }
                None => self.model.status = "select terminal text first".into(),
            },
            C::RenameTab => {
                if let Some((tab_id, label)) = focused_tab {
                    self.start_prompt(Prompt::RenameTab(tab_id, label), window, cx);
                }
            }
            C::CloseTab => {
                if let Some((tab_id, _)) = focused_tab {
                    self.close_guard
                        .arm(&format!("tab:{tab_id}"), std::time::Instant::now());
                    self.close_terminal_tab(&tab_id, cx);
                }
            }
            C::RenameSpace => {
                if let Some((workspace_id, label)) = focused_space {
                    self.start_prompt(Prompt::RenameSpace(workspace_id, label), window, cx);
                }
            }
            C::CloseSpace => {
                if let Some((workspace_id, _)) = focused_space {
                    self.close_guard
                        .arm(&format!("space:{workspace_id}"), std::time::Instant::now());
                    self.close_space(&workspace_id, cx);
                }
            }
            C::FocusSpace(workspace_id) => {
                self.request(requests::focus_workspace(&workspace_id), Pending::Ignore)
            }
            C::FocusPaneToward(direction) => self.focus_toward(direction, cx),
            C::ResizePane(direction) => self.grow_toward(direction, cx),
            C::SwapPane(direction) => self.swap_toward(direction, cx),
            C::ToggleZoom => self.toggle_zoom(&ZoomPane, window, cx),
            C::RenamePane => {
                if let Some((pane_id, label)) = self.focused_pane_label() {
                    self.start_prompt(Prompt::RenamePane(pane_id, label), window, cx);
                }
            }
            C::EditScrollback => self.edit_scrollback(cx),
            C::RightClickToProgram(program) => self.right_click_to_program(program, cx),
            C::MoveTab(delta) => self.move_tab_by(delta, cx),
            C::MoveSpace(delta) => self.move_space_by(delta, cx),
            C::ReloadConfig => self.reload_config(cx),
            C::Help => self.open_help(&OpenHelp, window, cx),
            C::OpenMemo => self.open_memo(window, cx),
            C::CopyMemo => self.copy_memo(cx),
            C::NextLayout => {
                let next = self.layouts.store.next_after(&self.layouts.chosen);
                self.choose_layout(&next, cx);
            }
            C::ChooseLayout(name) => self.choose_layout(&name, cx),
            C::PluginViewAction {
                view,
                item_id,
                revision,
                action,
            } => self.choose_plugin_item(view, item_id, Some(revision), Some(action), None),
            C::CopyLayout => self.copy_layout(cx),
            C::EditLayout => self.begin_layout_edit(cx),
            C::Integrations => self.open_integrations(cx),
            C::WhatsNew => self.open_release_notes(cx),
            C::FindInPane => {
                if let Some(pane_id) = self.focused_pane() {
                    self.start_prompt(Prompt::FindInPane(pane_id), window, cx);
                }
            }
            C::FindPrevious => match self.last_find.clone() {
                Some((pane_id, query, from)) => self.find_in_pane(pane_id, query, Some(from)),
                None => self.model.status = "find something in a pane first".into(),
            },
            C::MoveSpaceToTop => self.move_space_to_top(cx),
            C::JumpToPrompt(forward) => self.jump_to_prompt(forward, cx),
            C::GoToFile => self.open_file_palette(window, cx),
            C::SelectCommandOutput => self.select_command_output(cx),
            C::ClearPane => self.clear_pane(cx),
            C::Custom(command_id) => self.invoke_custom(&command_id, cx),
            C::OpenPalette => self.open_palette(&OpenPalette, window, cx),
            C::GoTo => {
                self.open_go_to(cx);
                self.picker_focus.focus(window, cx);
            }
            C::Worktrees => {
                self.open_picker(pickers::Picker::Worktrees(None), cx);
                self.card_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            C::Previews => self.open_picker(pickers::Picker::Previews(None), cx),
            C::StartPreviewAt(root) => {
                if !self.link().target.serves_previews_here() {
                    self.model.status = super::files::PREVIEW_ELSEWHERE.into();
                    cx.notify();
                    return;
                }
                let pane = self
                    .model
                    .files
                    .workspace_id
                    .as_deref()
                    .and_then(|workspace| {
                        self.model
                            .snapshot
                            .as_ref()
                            .and_then(|snapshot| requests::off_host_pane(snapshot, workspace))
                    });
                if let Some(method) = requests::preview_start(&root, None, pane.as_deref()) {
                    self.request(method, Pending::PreviewStarted);
                    self.model.status = format!("serving {}…", self.shown_path(&root));
                }
            }
            C::Assist => self.open_picker(
                pickers::Picker::Assist {
                    products: None,
                    running: Vec::new(),
                },
                cx,
            ),
            C::OpenSsh => self.open_picker(pickers::Picker::Hosts(None), cx),
            C::OpenContainer => self.open_picker(
                pickers::Picker::Containers {
                    host: None,
                    items: None,
                },
                cx,
            ),
            C::Settings => self.open_picker(pickers::Picker::Settings, cx),
            C::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.send_input(vec![ClientPaneInputEvent::Paste(text)], cx);
                }
            }
            C::FileOpen(path) => self.open_by_rules(path, None, window, cx),
            C::FileOpenWith { path, always } => {
                let items = self.open_with_menu(&path, always);
                self.open_menu(self.menu_at, items, cx);
            }
            C::FileOpenAs {
                path,
                opener,
                always,
            } => {
                if always {
                    self.keep_opener(&path, &opener);
                }
                self.open_as(path, opener, None, window, cx);
            }
            C::FileEditor(path) => self.open_in_editor(&path, None, cx),
            C::FilePreview(path) => {
                if crate::model::preview_kind(&path).is_some_and(|kind| kind.opens_directly()) {
                    self.open_file(path, cx);
                } else {
                    self.open_file(path.clone(), cx);
                    self.model.open_preview(&path);
                }
            }
            C::FileRename(path) => self.start_prompt(Prompt::Rename(path), window, cx),
            C::FileTrash(path) => {
                self.request(
                    requests::operate(FileOperation::Trash, vec![path], None),
                    Pending::Operate,
                );
            }
            C::FileDiff(path) => {
                self.open_file(path.clone(), cx);
                self.show_diff(path, cx);
            }
            C::FileDownload(path) => self.start_save(path),
            C::CopyText(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.model.status = "copied".into();
            }
            C::SwitchMachine(machine) => {
                self.switch_machine(machine, cx);
            }
            C::CloseFileTab(crate::model::FileTab::Document(path)) => self.close_document(&path),
            C::CloseFileTab(crate::model::FileTab::Preview(path)) => {
                self.model.close_preview(&path)
            }
            C::CloseFileTabs(keep, scope) => self.close_file_tabs(&keep, scope),
            C::FocusAgentOn(machine, pane_id) => {
                if self.switch_machine(machine, cx) {
                    self.model.main = Some(MainTab::Terminals);
                    self.request(requests::focus_pane(&pane_id), Pending::Ignore);
                }
            }
            C::FocusAgent(pane_id) => {
                self.model.main = Some(MainTab::Terminals);
                self.request(requests::focus_pane(&pane_id), Pending::Ignore);
            }
        }
        cx.notify();
    }

    pub(super) fn palette_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.palette else {
            return;
        };
        let count = self.palette_matches(cx).len();
        match event.keystroke.key.as_str() {
            "down" => self.palette = Some((index + 1).min(count.saturating_sub(1))),
            "up" => self.palette = Some(index.saturating_sub(1)),
            "escape" => {
                self.palette = None;
                self.file_palette = None;
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The palette over the window's top while it is open.
    pub(super) fn render_palette(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let selected = self.palette?;
        let matches = self.palette_matches(cx);
        Some(
            div()
                .absolute()
                .top(px(48.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(560.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(color::panel()))
                        .border_1()
                        .border_color(rgb(color::border()))
                        .capture_key_down(cx.listener(Self::palette_key))
                        .child(Input::new(&self.palette_input))
                        .children(self.file_palette.as_ref().and_then(|index| {
                            let note = match index {
                                FileIndex::Reading => "reading the file names…".to_owned(),
                                FileIndex::Missing(why) => why.clone(),
                                FileIndex::Ready { .. } => return None,
                            };
                            Some(
                                div()
                                    .px_2()
                                    .py_1()
                                    .text_sm()
                                    .text_color(rgb(color::muted()))
                                    .child(note),
                            )
                        }))
                        .children(matches.into_iter().take(14).enumerate().map(
                            |(index, entry)| {
                                let file = match &entry.command {
                                    crate::model::PaletteCommand::FileOpen(path) => {
                                        Some(path.clone())
                                    }
                                    _ => None,
                                };
                                div()
                                    .id(("palette", index))
                                    .flex()
                                    .flex_row()
                                    .justify_between()
                                    .gap_3()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .text_sm()
                                    .when(index == selected, |this| this.bg(rgb(color::selected())))
                                    .hover(|this| this.bg(rgb(color::hover())))
                                    .child(div().text_color(rgb(color::text())).child(entry.label))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(color::muted()))
                                            .child(entry.hint),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.palette = Some(index);
                                        this.run_palette(window, cx);
                                    }))
                                    .when_some(file, |this, path| {
                                        this.on_mouse_down(
                                            gpui::MouseButton::Right,
                                            cx.listener(
                                                move |this, event: &gpui::MouseDownEvent, _, cx| {
                                                    this.palette = None;
                                                    this.file_palette = None;
                                                    let items = this.file_menu(&path, false);
                                                    this.open_menu(event.position, items, cx);
                                                },
                                            ),
                                        )
                                    })
                            },
                        )),
                ),
        )
    }
}
