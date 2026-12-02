//! The files layer, open documents and their changes.

use super::*;
use gpui_kit_assets::IconName;

/// What a preview says when the server is not on this machine: it serves
/// on its own loopback, which a browser here cannot reach.
pub(super) const PREVIEW_ELSEWHERE: &str = "preview needs the herdr server on this machine";

impl HerdrApp {
    /// Opens `path` in `$EDITOR` in the space's pane, at `line` when given,
    /// and shows the terminals so the editor is in view.
    pub(super) fn open_in_editor(
        &mut self,
        path: &str,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let method =
            self.model
                .files
                .workspace_id
                .as_deref()
                .and_then(|workspace| {
                    self.model.snapshot.as_ref().and_then(|snapshot| {
                        requests::open_in_editor(snapshot, workspace, path, line)
                    })
                });
        let Some(method) = method else {
            self.model.status = "no pane to open the editor in".into();
            return;
        };
        self.model.main = Some(MainTab::Terminals);
        self.request(method, Pending::Ignore);
        cx.notify();
    }

    /// Creates the editor of a newly read document, or follows the disk in
    /// an unedited one.
    pub(super) fn sync_editor(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.model.document(path) else {
            return;
        };
        let text = document.text.clone();
        if let Some(editor) = self.editors.get(path) {
            if editor.read(cx).value().as_ref() != text {
                editor.update(cx, |editor, cx| {
                    // Why the caret is kept: the disk moved under an unedited
                    // document, and normal mode needs the caret on the text.
                    let at = editor.cursor();
                    editor.set_value(text, window, cx);
                    let clamped = crate::vim::normal_clamp(editor.value().as_ref(), at);
                    editor.set_selected_range(clamped..clamped, cx);
                });
                // Why back to normal mode: a selection or a half-typed
                // command was made against the text the disk replaced.
                if self.vim_path.as_deref() == Some(path) {
                    self.vim.reset();
                    // Why at once: read-only follows mode changes made by
                    // keys, and an input method could type in meanwhile.
                    self.sync_vim_readonly(cx);
                }
            }
            return;
        }
        let language = language_for(path);
        let editor = cx.new(|cx| {
            // Why no soft wrap: code reads by its lines, and a wrapped line
            // would no longer match the line numbers agents and tools report.
            let mut state = EditorState::new(window, cx)
                .language(language)
                .soft_wrap(false);
            state.set_value(text, window, cx);
            state
        });
        // Why read-only from the start: vim's normal mode takes the keys.
        editor.update(cx, |state, cx| {
            state.set_readonly(self.settings.vim_mode, cx)
        });
        let watched = path.to_owned();
        let subscription = cx.subscribe_in(
            &editor,
            window,
            move |this, editor, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    let value = editor.read(cx).value().to_string();
                    if let Some(document) = this.model.document_mut(&watched) {
                        document.text = value;
                    }
                    cx.notify();
                }
            },
        );
        self._subscriptions.push(subscription);
        self.editors.insert(path.to_owned(), editor);
    }

    pub(super) fn list(&mut self, workspace: String, path: Option<String>) {
        let Some(snapshot) = self.model.snapshot.as_ref() else {
            return;
        };
        let method = requests::list_directory(snapshot, &workspace, path);
        self.request(method, Pending::List);
    }

    pub(super) fn refresh_files(&mut self) {
        let Some(workspace) = self.model.files.workspace_id.clone() else {
            return;
        };
        let directories = self.model.files.visible_directories();
        if directories.is_empty() {
            self.list(workspace, None);
            return;
        }
        for directory in directories {
            self.list(workspace.clone(), Some(directory));
        }
    }

    /// The details band: the selected path as the server reports it.
    fn render_details(&self) -> Option<impl IntoElement> {
        let (path, stat) = self.details.as_ref()?;
        if self.model.files.selected.as_deref() != Some(path.as_str()) {
            return None;
        }
        let lines = crate::details::lines(stat, self.model.files.git.get(path).map(String::as_str));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(rgb(color::border()))
                .children(lines.into_iter().enumerate().map(|(index, line)| {
                    // Why only the name stays on one line: the facts wrap
                    // in a narrow sidebar rather than lose their end.
                    div()
                        .text_xs()
                        .when(index == 0, |this| {
                            this.whitespace_nowrap().overflow_hidden().text_ellipsis()
                        })
                        .text_color(rgb(if index == 0 {
                            color::text()
                        } else {
                            color::muted()
                        }))
                        .child(line)
                })),
        )
    }

    /// Reads the facts of the selected path for the details band, unless
    /// they are the ones shown.
    pub(super) fn refresh_details(&mut self) {
        let Some(path) = self.model.files.selected.clone() else {
            self.details = None;
            return;
        };
        if self
            .details
            .as_ref()
            .is_some_and(|(shown, _)| *shown == path)
        {
            return;
        }
        let method = self
            .model
            .files
            .workspace_id
            .as_deref()
            .and_then(|workspace| {
                self.model
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| requests::stat(snapshot, workspace, &path))
            });
        if let Some(method) = method {
            self.request(method, Pending::Stat(path));
        }
    }

    pub(super) fn open_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.model.files.selected = Some(path.clone());
        self.refresh_details();
        if crate::model::is_image(&path) {
            self.model.open_preview(&path);
            if !self.images.contains_key(&path) {
                self.load_image(path);
            }
            cx.notify();
            return;
        }
        let previous = self.model.main.clone();
        if self.model.open_document(&path) {
            let (Some(snapshot), Some(workspace)) = (
                self.model.snapshot.as_ref(),
                self.model.files.workspace_id.clone(),
            ) else {
                return;
            };
            let method = requests::read_file(snapshot, &workspace, &path, None);
            self.request(
                method,
                Pending::Read {
                    workspace: Some(workspace),
                    opened: Some((path, previous)),
                    tree_root: self.model.files.root.clone(),
                },
            );
        }
        cx.notify();
    }

    pub(super) fn save(&mut self, _: &SaveFile, _window: &mut Window, cx: &mut Context<Self>) {
        let MainTab::Document(path) = self.model.main_tab() else {
            return;
        };
        self.save_document(path, None, cx);
    }

    /// Saves `path` and, once it lands, sends `then_preview`. Returns
    /// whether the save was asked for.
    fn save_document(
        &mut self,
        path: String,
        then_preview: Option<Box<Method>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(document) = self.model.document(&path) else {
            return false;
        };
        // The space the file came from, not the one shown now.
        let Some(workspace) = document
            .workspace_id
            .clone()
            .or_else(|| self.model.files.workspace_id.clone())
        else {
            return false;
        };
        let Some(snapshot) = self.model.snapshot.as_ref() else {
            return false;
        };
        let off_host = requests::off_host_pane(snapshot, &workspace).is_some();
        let method_name = if off_host {
            "pane.file.write"
        } else {
            "files.replace"
        };
        if !self.supports(method_name) {
            self.model.status = "this server cannot save files of this space".into();
            cx.notify();
            return false;
        }
        let method = requests::save_file(
            snapshot,
            &workspace,
            &path,
            &document.revision,
            &document.text,
        );
        let text = document.text.clone();
        self.request(
            method,
            Pending::Save {
                path,
                text,
                then_preview,
            },
        );
        self.model.status = "saving…".into();
        cx.notify();
        true
    }

    /// Reads open documents, the tree and its Git state again every
    /// `POLL_INTERVAL`, so edits made on disk by agents show by themselves.
    pub(super) fn start_polling(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            if this.update(cx, |this, cx| this.poll(cx)).is_err() {
                break;
            }
        })
        .detach();
    }

    pub(super) fn poll(&mut self, cx: &mut Context<Self>) {
        if self.toasts.expire(std::time::Instant::now()) {
            cx.notify();
        }
        for index in 0..self.links.len() {
            let link = &mut self.links[index];
            if let Some(lost) = link
                .queue
                .expire(std::time::Instant::now(), REQUEST_TIMEOUT)
            {
                link.pending.remove(&lost);
                self.pump(index);
            }
        }
        if self.link().connection.is_none() || self.model.snapshot.is_none() {
            return;
        }
        // Why only on an idle lane: a slow off-host link would otherwise pile
        // up rereads behind the reader's own requests.
        if !self.link().queue.is_idle() {
            return;
        }
        if let Some(snapshot) = self.model.snapshot.as_ref() {
            let current = self.model.files.workspace_id.clone();
            let methods = self
                .model
                .documents_to_poll()
                .into_iter()
                .filter(|(path, ..)| !crate::model::is_image(path))
                .filter_map(|(path, revision, workspace)| {
                    let workspace = workspace.or_else(|| current.clone())?;
                    Some(requests::read_file(
                        snapshot,
                        &workspace,
                        &path,
                        Some(revision),
                    ))
                })
                .collect::<Vec<_>>();
            for method in methods {
                self.request(method, Pending::Poll);
            }
        }
        self.refresh_files();
        self.request_git_status();
        if let MainTab::Diff(path) = self.model.main_tab() {
            self.request(requests::diff(&path), Pending::Diff(path));
        }
        cx.notify();
    }

    pub(super) fn request_git_status(&mut self) {
        if !self.supports("files.git_status") || current_space_off_host(&self.model) {
            return;
        }
        if self
            .link()
            .pending
            .values()
            .any(|pending| matches!(pending, Pending::GitStatus(_)))
        {
            return;
        }
        if let Some(root) = self.model.files.root.clone() {
            if self.not_git.as_deref() == Some(root.as_str()) {
                return;
            }
            self.request(
                requests::git_status(&root),
                Pending::GitStatus(root.clone()),
            );
        }
    }

    pub(super) fn show_diff(&mut self, path: String, cx: &mut Context<Self>) {
        self.request(requests::diff(&path), Pending::Diff(path.clone()));
        self.model.main = Some(MainTab::Diff(path));
        cx.notify();
    }

    /// Switches the shown document between its text and its diff.
    pub(super) fn toggle_diff(
        &mut self,
        _: &ShowDiff,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.model.main_tab() {
            MainTab::Document(path) => self.show_diff(path, cx),
            MainTab::Diff(path) => {
                self.model.main = Some(MainTab::Document(path));
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn refresh(
        &mut self,
        _: &RefreshFiles,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.not_git = None;
        self.refresh_files();
        cx.notify();
    }

    /// The folder new files go in: the selected folder, the selected file's
    /// folder, or the root.
    pub(super) fn target_directory(&self) -> Option<String> {
        let rows = self.model.files.rows();
        if let Some(selected) = &self.model.files.selected {
            if let Some(row) = rows.iter().find(|row| &row.path == selected) {
                if row.directory {
                    return Some(row.path.clone());
                }
                return selected
                    .rsplit_once('/')
                    .map(|(parent, _)| parent.to_owned());
            }
        }
        self.model.files.root.clone()
    }

    pub(super) fn render_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = self.model.snapshot.as_ref() else {
            return div().into_any_element();
        };
        let space = current_space(snapshot);
        let chip = div()
            .id("current-space")
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .mx_2()
            .mt_2()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(color::selected()))
            .cursor_pointer()
            .children(space.as_ref().map(|space| dot(space.status)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .overflow_hidden()
                            .text_color(rgb(color::text()))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(
                                space
                                    .as_ref()
                                    .map_or("no space".to_owned(), |space| space.label.clone()),
                            ),
                    )
                    .children(space.as_ref().and_then(|space| space.detail.clone()).map(
                        |detail| {
                            div()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .overflow_hidden()
                                .text_xs()
                                .text_color(rgb(color::muted()))
                                .child(detail)
                        },
                    )),
            )
            .child(div().text_color(rgb(color::accent())).child("▾"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.space_picker = !this.space_picker;
                cx.notify();
            }));
        let picker = self.space_picker.then(|| {
            div()
                .flex()
                .flex_col()
                .mx_2()
                .p_1()
                .rounded_md()
                .bg(rgb(color::panel()))
                .border_1()
                .border_color(rgb(color::border()))
                .children(
                    snapshot
                        .workspaces
                        .iter()
                        .enumerate()
                        .map(|(index, workspace)| {
                            let id = workspace.workspace_id.clone();
                            div()
                                .id(("pick-space", index))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|this| this.bg(rgb(color::hover())))
                                .child(dot(workspace.agent_status))
                                .child(
                                    div()
                                        .text_color(rgb(color::text()))
                                        .child(workspace.label.clone()),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.space_picker = false;
                                    this.request(requests::focus_workspace(&id), Pending::Ignore);
                                    cx.notify();
                                }))
                        }),
                )
        });
        let root = self
            .model
            .files
            .root
            .clone()
            .unwrap_or_else(|| "loading…".into());
        let toolbar_button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .text_color(rgb(color::muted()))
                .cursor_pointer()
                .hover(|this| this.bg(rgb(color::hover())).text_color(rgb(color::text())))
                .child(label)
        };
        let has_selection = self.model.files.selected.is_some();
        // Why icons with the name only on hover: six words wrapped onto two
        // rows above the tree, and the shapes are the usual ones for these.
        let icon_button = |id: &'static str, icon: IconName, name: &'static str, enabled: bool| {
            div()
                .id(id)
                .p_1()
                .rounded_md()
                .text_sm()
                .text_color(rgb(if enabled {
                    color::muted()
                } else {
                    color::border()
                }))
                .when(enabled, |this| {
                    this.cursor_pointer()
                        .hover(|this| this.bg(rgb(color::hover())).text_color(rgb(color::text())))
                })
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(name).build(window, cx)
                })
                .child(gpui_component::Icon::new(icon))
        };
        let host_only = !space.as_ref().is_some_and(|space| space.off_host);
        let toolbar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_0p5()
            .px_2()
            .child(
                icon_button("files-refresh", IconName::RefreshCw, "Refresh", true).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.not_git = None;
                        this.refresh_files();
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button(
                    "files-editor",
                    IconName::SquareTerminal,
                    "Open in the terminal's editor",
                    has_selection,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let file = this.model.files.selected.clone().filter(|path| {
                        this.model
                            .files
                            .rows()
                            .iter()
                            .any(|row| &row.path == path && !row.directory)
                    });
                    match file {
                        Some(path) => this.open_in_editor(&path, None, cx),
                        None => {
                            this.model.status = "select a file to open".into();
                            cx.notify();
                        }
                    }
                })),
            )
            .when(host_only, |this| {
                this.child(
                    icon_button("files-new-file", IconName::FilePlus, "New file", true).on_click(
                        cx.listener(|this, _, window, cx| {
                            if let Some(directory) = this.target_directory() {
                                this.start_prompt(Prompt::NewFile(directory), window, cx);
                            }
                        }),
                    ),
                )
                .child(
                    icon_button("files-new-folder", IconName::FolderPlus, "New folder", true)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(directory) = this.target_directory() {
                                this.start_prompt(Prompt::NewFolder(directory), window, cx);
                            }
                        })),
                )
                .child(
                    icon_button("files-rename", IconName::Pencil, "Rename", has_selection)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(path) = this.model.files.selected.clone() {
                                this.start_prompt(Prompt::Rename(path), window, cx);
                            }
                        })),
                )
                .child(
                    icon_button(
                        "files-trash",
                        IconName::Trash,
                        "Move to trash",
                        has_selection,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(path) = this.model.files.selected.take() {
                            this.request(
                                requests::operate(FileOperation::Trash, vec![path], None),
                                Pending::Operate,
                            );
                            cx.notify();
                        }
                    })),
                )
            });
        let prompt = self.prompt.as_ref().and_then(|prompt| {
            let label = match prompt {
                Prompt::NewFile(_) => "New file name",
                Prompt::NewFolder(_) => "New folder name",
                Prompt::Rename(_) => "Rename to",
                Prompt::RenameTab(..)
                | Prompt::RenameSpace(..)
                | Prompt::RenamePane(..)
                | Prompt::FindInPane(..) => return None,
            };
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .child(div().text_xs().text_color(rgb(color::muted())).child(label))
                    .child(Input::new(&self.prompt_input).small()),
            )
        });
        let upload_choice = self
            .upload
            .as_ref()
            .filter(|_| self.upload_collision.is_none())
            .map(|upload| {
                let choice = |id: &'static str, label: &'static str, collision| {
                    toolbar_button(id, label).on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_upload_collision(collision);
                        cx.notify();
                    }))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(color::blocked()))
                            .child(format!("{} already here", upload.conflicts.join(", "))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_1()
                            .child(choice(
                                "upload-keep-both",
                                "Keep both",
                                Some(PaneUploadCollision::Rename),
                            ))
                            .child(choice(
                                "upload-replace",
                                "Replace",
                                Some(PaneUploadCollision::Replace),
                            ))
                            .child(choice("upload-cancel", "Cancel", None)),
                    )
            });
        let rows = self.model.files.rows();
        let selected = self.model.files.selected.clone();
        let tree = div()
            .id("files-tree")
            .flex()
            .flex_col()
            .flex_1()
            .px_2()
            .pb_2()
            .overflow_y_scroll()
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                let path = row.path.clone();
                let drop_path = row.path.clone();
                let is_selected = selected.as_deref() == Some(row.path.as_str());
                let directory = row.directory;
                let change = self.model.files.row_change(&row);
                let icon = if directory {
                    if row.expanded {
                        "▾"
                    } else {
                        "▸"
                    }
                } else {
                    " "
                };
                let menu_path = row.path.clone();
                div()
                    .id(("file", index))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            this.model.files.selected = Some(menu_path.clone());
                            let items = this.file_menu(&menu_path, directory);
                            this.open_menu(event.position, items, cx);
                        }),
                    )
                    .flex()
                    .flex_row()
                    .gap_1()
                    .pl(px(8. + row.depth as f32 * 14.))
                    .pr_2()
                    .py_px()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(rgb(if row.ignored {
                        color::muted()
                    } else {
                        color::text()
                    }))
                    .when(is_selected, |this| this.bg(rgb(color::selected())))
                    .hover(|this| this.bg(rgb(color::hover())))
                    .child(div().w(px(10.)).text_color(rgb(color::muted())).child(icon))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .overflow_hidden()
                            .when_some(change.map(change_color), |this, color| {
                                this.text_color(rgb(color))
                            })
                            .child(row.name.clone()),
                    )
                    .when_some(change.filter(|_| !directory), |this, change| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(rgb(change_color(change)))
                                .child(change_mark(change)),
                        )
                    })
                    .when(directory, |this| {
                        this.drag_over::<ExternalPaths>(|style, _, _, _| {
                            style.bg(rgb(color::selected()))
                        })
                        .on_drop(cx.listener(
                            move |this, paths: &ExternalPaths, _, cx| {
                                this.start_upload(paths.paths(), drop_path.clone());
                                cx.notify();
                            },
                        ))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if directory {
                            this.model.files.selected = Some(path.clone());
                            this.refresh_details();
                            if let Some(listing) = this.model.files.toggle(&path) {
                                if let Some(workspace) = this.model.files.workspace_id.clone() {
                                    this.list(workspace, Some(listing));
                                }
                            }
                            cx.notify();
                        } else {
                            this.open_file(path.clone(), cx);
                        }
                    }))
            }));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .gap_2()
            .overflow_hidden()
            .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(rgb(color::hover())))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(directory) = this.target_directory() {
                    this.start_upload(paths.paths(), directory);
                }
                cx.notify();
            }))
            .child(chip)
            .children(picker)
            .child(
                div()
                    .px_3()
                    .text_xs()
                    .text_color(rgb(color::muted()))
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .overflow_hidden()
                    .child(root),
            )
            .child(div().px_2().child(Input::new(&self.search_input).small()))
            .child(toolbar)
            .children(prompt)
            .children(upload_choice)
            .child(tree)
            .children(self.render_details())
            .into_any_element()
    }

    pub(super) fn render_document(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(document) = self.model.document(path) else {
            return div()
                .p_4()
                .text_color(rgb(color::muted()))
                .child("loading…")
                .into_any_element();
        };
        let markdown = language_for(path) == "markdown";
        let html = crate::model::is_html(path);
        let image = crate::model::is_image(path);
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(rgb(color::muted()))
            .border_b_1()
            .border_color(rgb(color::border()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .overflow_hidden()
                    .child(self.shown_path(path)),
            )
            .when(document.conflict, |this| {
                this.child(
                    div()
                        .id("reload")
                        .text_color(rgb(color::blocked()))
                        .cursor_pointer()
                        .child("changed on disk · reload")
                        .on_click(cx.listener({
                            let path = path.to_owned();
                            move |this, _, window, cx| {
                                if let Some(document) = this.model.document_mut(&path) {
                                    document.text = document.saved.clone();
                                    document.conflict = false;
                                    document.revision.clear();
                                }
                                let workspace = this
                                    .model
                                    .document(&path)
                                    .and_then(|document| document.workspace_id.clone())
                                    .or_else(|| this.model.files.workspace_id.clone());
                                if let (Some(snapshot), Some(workspace)) =
                                    (this.model.snapshot.as_ref(), workspace)
                                {
                                    let method =
                                        requests::read_file(snapshot, &workspace, &path, None);
                                    this.request(
                                        method,
                                        Pending::Read {
                                            workspace: Some(workspace),
                                            opened: None,
                                            tree_root: None,
                                        },
                                    );
                                }
                                if let Some(editor) = this.editors.get(&path) {
                                    let saved = this
                                        .model
                                        .document(&path)
                                        .map(|d| d.saved.clone())
                                        .unwrap_or_default();
                                    editor.update(cx, |editor, cx| {
                                        editor.set_value(saved, window, cx)
                                    });
                                }
                                cx.notify();
                            }
                        })),
                )
            })
            .when(
                self.supports("file.diff")
                    && !image
                    && !current_space_off_host(&self.model)
                    && self.model.files.git.contains_key(path),
                |this| {
                    let path = path.to_owned();
                    this.child(
                        div()
                            .id("show-diff")
                            .cursor_pointer()
                            .text_color(rgb(color::accent()))
                            .child("diff")
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.show_diff(path.clone(), cx)),
                            ),
                    )
                },
            )
            .when(markdown, |this| {
                let path = path.to_owned();
                this.child(
                    div()
                        .id("open-preview")
                        .cursor_pointer()
                        .text_color(rgb(color::accent()))
                        .child("preview")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.model.open_preview(&path);
                            cx.notify();
                        })),
                )
            })
            // Why advertised, not supported: an empty method list counts as
            // everything, and an old server would refuse after a save.
            .when(html && self.link().advertises("preview.start"), |this| {
                let path = path.to_owned();
                this.child(
                    div()
                        .id("open-browser-preview")
                        .cursor_pointer()
                        .text_color(rgb(color::accent()))
                        .child("preview")
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.open_in_browser(path.clone(), cx);
                        })),
                )
            })
            .when(!image, |this| {
                this.child(if document.dirty() {
                    "unsaved · Ctrl+S"
                } else {
                    "saved"
                })
            });
        let body: AnyElement = if let Some(editor) = self.editors.get(path) {
            div()
                .flex_1()
                .key_context("Document")
                .on_action(cx.listener(Self::save))
                .child(Editor::new(editor).h_full().bordered(false))
                .into_any_element()
        } else {
            div().into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(color::panel()))
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// Serves the tree root `path` was opened under to a browser and opens
    /// `path` there. Unsaved edits are saved first and the preview starts
    /// only once the save lands, so a refused save never shows the old
    /// file. Starting the same root again reuses the running preview.
    pub(super) fn open_in_browser(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.link().target.serves_previews_here() {
            self.model.status = PREVIEW_ELSEWHERE.into();
            cx.notify();
            return;
        }
        let Some(root) =
            crate::model::browser_preview_root(self.model.preview_tree_root(&path), &path)
        else {
            return;
        };
        let workspace = self
            .model
            .document(&path)
            .and_then(|document| document.workspace_id.clone())
            .or_else(|| self.model.files.workspace_id.clone());
        let pane = workspace.as_deref().and_then(|workspace| {
            self.model
                .snapshot
                .as_ref()
                .and_then(|snapshot| requests::off_host_pane(snapshot, workspace))
        });
        let Some(method) = requests::preview_start(&root, Some(&path), pane.as_deref()) else {
            return;
        };
        if self.model.document(&path).is_some_and(|d| d.dirty()) {
            // The save says why when it is refused or fails.
            self.save_document(path, Some(Box::new(method)), cx);
            return;
        }
        self.request(method, Pending::PreviewStarted);
        self.model.status = format!("serving {}…", self.shown_path(&path));
        cx.notify();
    }

    /// Reads an image's bytes: with `file.read_bytes` on the server's host,
    /// otherwise through the space's pane with `pane.download.*`, which
    /// older servers and ssh hosts and containers offer.
    pub(super) fn load_image(&mut self, path: String) {
        self.image_errors.remove(&path);
        if self.supports("file.read_bytes") && !current_space_off_host(&self.model) {
            self.request(requests::read_bytes(&path), Pending::Bytes(path));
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
                    .and_then(|snapshot| requests::space_pane(snapshot, workspace))
            });
        match pane.filter(|_| self.supports("pane.download.begin")) {
            Some(pane_id) => self.request(
                Method::PaneDownloadBegin(herdr::api::schema::PaneDownloadBeginParams {
                    pane_id: Some(pane_id),
                    paths: vec![path.clone()],
                    max_bytes: None,
                }),
                Pending::ImageBegin(path),
            ),
            None => {
                self.image_errors
                    .insert(path, "this server cannot send images".into());
            }
        }
    }

    /// Saves a file or folder of the space in this machine's downloads
    /// folder, through the space's pane.
    pub(super) fn start_save(&mut self, path: String) {
        if self.saving.is_some() || self.download.busy() {
            self.model.status = "a download is still running".into();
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
                    .and_then(|snapshot| requests::space_pane(snapshot, workspace))
            });
        match pane.filter(|_| self.supports("pane.download.begin")) {
            Some(pane_id) => {
                self.download.claim(self.active);
                self.model.status = format!("downloading {}…", self.shown_path(&path));
                self.request(
                    Method::PaneDownloadBegin(herdr::api::schema::PaneDownloadBeginParams {
                        pane_id: Some(pane_id),
                        paths: vec![path],
                        max_bytes: None,
                    }),
                    Pending::SaveStream,
                );
            }
            None => self.model.status = "this server cannot send files".into(),
        }
    }

    /// Takes one answer of a save: writes its records, then asks for the
    /// next part until the stream ends.
    pub(super) fn continue_save(&mut self, result: ResponseResult) {
        let step: std::io::Result<bool> = match result {
            ResponseResult::PaneDownloadStarted(started) => {
                match crate::save::downloads_dir()
                    .ok_or_else(|| std::io::Error::other("no downloads folder"))
                    .and_then(|dir| crate::save::TreeSaver::new(dir, &started.names))
                {
                    Ok(saver) => {
                        self.saving = Some((started.download_id, 0, saver));
                        Ok(false)
                    }
                    Err(error) => Err(error),
                }
            }
            ResponseResult::PaneDownloadChunk(chunk) => match self.saving.as_mut() {
                Some((_, seq, saver)) => {
                    *seq = chunk.seq + 1;
                    chunk
                        .records
                        .into_iter()
                        .try_for_each(|record| saver.write(record))
                        .map(|()| chunk.done)
                }
                None => return,
            },
            _ => return,
        };
        match step {
            Ok(false) => {
                if let Some((id, seq, _)) = self.saving.as_ref() {
                    let read = herdr::api::schema::PaneDownloadReadParams {
                        download_id: id.clone(),
                        seq: *seq,
                    };
                    self.request(Method::PaneDownloadRead(read), Pending::SaveStream);
                }
            }
            Ok(true) => {
                self.download.release();
                if let Some((_, _, saver)) = self.saving.take() {
                    self.model.status = match saver.saved.first() {
                        Some(path) => format!("downloaded to {}", path.display()),
                        None => "downloaded".into(),
                    };
                }
            }
            Err(error) => {
                self.download.release();
                if let Some((id, _, _)) = self.saving.take() {
                    self.request(
                        Method::PaneDownloadCancel(herdr::api::schema::PaneDownloadCancelParams {
                            download_id: id,
                        }),
                        Pending::Ignore,
                    );
                }
                self.model.status = format!("download stopped: {error}");
            }
        }
    }

    /// Takes one answer of an image download, asking for the next part or
    /// showing the image once every byte arrived.
    pub(super) fn continue_image(&mut self, path: String, result: ResponseResult) {
        let step = match result {
            ResponseResult::PaneDownloadStarted(started) => {
                match crate::download::FileDownload::new(started.download_id, started.bytes) {
                    Ok(download) => {
                        self.downloads.insert(path.clone(), download);
                        Ok(crate::download::Step::More)
                    }
                    Err(error) => Err(error),
                }
            }
            ResponseResult::PaneDownloadChunk(chunk) => match self.downloads.get_mut(&path) {
                Some(download) => download.accept(chunk),
                None => return,
            },
            _ => return,
        };
        match step {
            Ok(crate::download::Step::More) => {
                if let Some(download) = self.downloads.get(&path) {
                    let read = herdr::api::schema::PaneDownloadReadParams {
                        download_id: download.id.clone(),
                        seq: download.seq,
                    };
                    self.request(Method::PaneDownloadRead(read), Pending::ImageRead(path));
                }
            }
            Ok(crate::download::Step::Done(bytes)) => {
                self.downloads.remove(&path);
                let format = image_format(&path);
                self.images
                    .insert(path, Arc::new(gpui::Image::from_bytes(format, bytes)));
            }
            Err(error) => self.fail_image(path, error),
        }
    }

    /// Shows why an image is not shown, ending its download if one runs.
    pub(super) fn fail_image(&mut self, path: String, error: String) {
        if let Some(download) = self.downloads.remove(&path) {
            self.request(
                Method::PaneDownloadCancel(herdr::api::schema::PaneDownloadCancelParams {
                    download_id: download.id,
                }),
                Pending::Ignore,
            );
        }
        self.image_errors.insert(path, error);
    }

    /// A preview tab: the image, or the Markdown rendered from the text the
    /// document holds now, so edits show before they are saved.
    pub(super) fn render_preview(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        let edit_path = path.to_owned();
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(rgb(color::muted()))
            .border_b_1()
            .border_color(rgb(color::border()))
            .child(
                div()
                    .text_color(rgb(color::text()))
                    .child(self.shown_path(path)),
            )
            .when(!crate::model::is_image(path), |this| {
                this.child(
                    div()
                        .id("preview-edit")
                        .cursor_pointer()
                        .text_color(rgb(color::accent()))
                        .child("edit")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_file(edit_path.clone(), cx);
                        })),
                )
            });
        let body: AnyElement = if crate::model::is_image(path) {
            match (self.images.get(path), self.image_errors.get(path)) {
                (Some(image), _) => div()
                    .id("image-view")
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_4()
                    .overflow_hidden()
                    .child(gpui::img(image.clone()).max_w_full().max_h_full())
                    .into_any_element(),
                (None, Some(error)) => div()
                    .p_4()
                    .text_color(rgb(color::blocked()))
                    .child(format!("{name} cannot be shown: {error}"))
                    .into_any_element(),
                (None, None) => div()
                    .p_4()
                    .text_color(rgb(color::muted()))
                    .child("loading image…")
                    .into_any_element(),
            }
        } else {
            let text = self
                .editors
                .get(path)
                .map(|editor| editor.read(cx).value().to_string())
                .or_else(|| {
                    self.model
                        .document(path)
                        .map(|document| document.text.clone())
                })
                .unwrap_or_default();
            div()
                .id("markdown-preview")
                .flex_1()
                .p_4()
                .overflow_y_scroll()
                .child(gpui_component::text::TextView::markdown(
                    SharedString::from(format!("preview-{path}")),
                    text,
                ))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(color::panel()))
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// `path` as the reader thinks of it: relative to the space's root.
    pub(super) fn shown_path(&self, path: &str) -> String {
        self.model
            .files
            .root
            .as_deref()
            .and_then(|root| path.strip_prefix(root))
            .map(|rest| rest.trim_start_matches('/').to_owned())
            .filter(|rest| !rest.is_empty())
            .unwrap_or_else(|| path.to_owned())
    }

    pub(super) fn render_diff(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(rgb(color::muted()))
            .border_b_1()
            .border_color(rgb(color::border()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .overflow_hidden()
                    .child(format!("{} · changes against HEAD", self.shown_path(path))),
            )
            .child(
                div()
                    .id("diff-back")
                    .cursor_pointer()
                    .text_color(rgb(color::accent()))
                    .child("edit")
                    .on_click(cx.listener({
                        let path = path.to_owned();
                        move |this, _, _, cx| {
                            this.model.main = Some(MainTab::Document(path.clone()));
                            cx.notify();
                        }
                    })),
            );
        let body = match self.model.diffs.get(path) {
            None => div()
                .p_4()
                .text_color(rgb(color::muted()))
                .child("reading the diff…")
                .into_any_element(),
            Some(view) if view.text.is_empty() => div()
                .p_4()
                .text_color(rgb(color::muted()))
                .child("no changes against HEAD")
                .into_any_element(),
            Some(view) => div()
                .id("diff-lines")
                .flex_1()
                .flex()
                .flex_col()
                .px_3()
                .py_2()
                .overflow_y_scroll()
                .font(self.terminal.read(cx).font())
                .text_sm()
                .children(view.text.lines().map(|line| {
                    let (fg, bg) = match crate::model::diff_line(line) {
                        crate::model::DiffLine::Added => (color::done(), Some(0x16261c)),
                        crate::model::DiffLine::Removed => (color::blocked(), Some(0x2a1a1a)),
                        crate::model::DiffLine::Hunk => (color::accent(), None),
                        crate::model::DiffLine::Header => (color::muted(), None),
                        crate::model::DiffLine::Context => (color::text(), None),
                    };
                    div()
                        .whitespace_nowrap()
                        .text_color(rgb(fg))
                        .when_some(bg, |this, bg| this.bg(rgb(bg)))
                        .child(if line.is_empty() {
                            " ".to_owned()
                        } else {
                            line.to_owned()
                        })
                }))
                .when(view.truncated, |this| {
                    this.child(
                        div()
                            .text_color(rgb(color::muted()))
                            .child("… the diff is longer than 1 MiB"),
                    )
                })
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(color::panel()))
            .child(header)
            .child(body)
            .into_any_element()
    }
}
