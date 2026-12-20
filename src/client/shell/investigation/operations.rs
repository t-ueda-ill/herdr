use super::super::file_viewer::FileLocation;
use super::*;
use crate::api::schema::*;

pub(in crate::client::shell) fn prepare_document(
    tab: &mut Investigation,
    document: FileDocument,
) -> Result<(), String> {
    if !matches!(tab.dialog, Some(Dialog::Replace { .. })) {
        return Ok(());
    }
    let selected: Vec<_> = tab
        .matches
        .iter()
        .enumerate()
        .filter(|(i, m)| m.path == document.path && !tab.omitted.contains(i))
        .map(|(_, m)| m)
        .collect();
    if selected.iter().any(|m| m.revision != document.revision) {
        return Err(format!(
            "{} changed; search again before replacing",
            document.path
        ));
    }
    let offsets: Vec<_> = selected.iter().map(|m| (m.start, m.end)).collect();
    let query = tab.query.to_string();
    let replacement = tab.replacement.to_string();
    let after = crate::api::replace::replaced_text(
        &crate::api::replace::ReplaceQuery {
            query: &query,
            regex: tab.regex,
            case_sensitive: tab.case_sensitive,
            whole_word: tab.whole_word,
            replacement: &replacement,
        },
        &document.text,
        &offsets,
    )?;
    if after != document.text {
        let before_lines: Vec<_> = document.text.lines().collect();
        let after_lines: Vec<_> = after.lines().collect();
        let mut diff = vec![format!("--- {}", document.path)];
        for index in 0..before_lines.len().max(after_lines.len()) {
            let a = before_lines.get(index);
            let b = after_lines.get(index);
            if a != b {
                if let Some(a) = a {
                    diff.push(format!("-{} {a}", index + 1));
                }
                if let Some(b) = b {
                    diff.push(format!("+{} {b}", index + 1));
                }
            }
        }
        if tab.plan.iter().map(|p| p.after.text.len()).sum::<usize>() + after.len() > 512 * 1024 {
            return Err("replacement exceeds the 512 KiB batch limit; narrow the search".into());
        }
        tab.plan.push(Replacement {
            diff,
            before: FileChange {
                path: document.path.clone(),
                revision: document.revision.clone(),
                text: document.text,
            },
            after: FileChange {
                path: document.path,
                revision: document.revision,
                text: after,
            },
        });
    }
    Ok(())
}
/// Said in place of content search, replacement and file operations, which
/// only know the host's filesystem.
pub(in crate::client::shell) fn unavailable_notice(location: &FileLocation) -> String {
    format!("not available inside {}", location.label())
}
/// Folder that new entries and pasted files go into: the root when
/// `at_root`, else the selected folder, falling back to the root.
fn destination_dir(browser: &ClientFileViewerOverlay, at_root: bool) -> String {
    browser
        .selected_entry()
        .filter(|entry| entry.is_dir && !at_root)
        .map(|entry| entry.path.clone())
        .or_else(|| browser.root.clone())
        .unwrap_or_default()
}
impl ClientShellState {
    /// Runs a workbench menu action. Returns false when no tab is shown or
    /// the label names no action, so a label added to a menu without an
    /// action here is caught by the tests rather than doing nothing.
    pub(in crate::client::shell) fn investigation_menu_action(
        &mut self,
        label: &str,
        outcome: &mut ClientShellInput,
    ) -> bool {
        // Why before every other label: a saved search may be named like one.
        if let Some(tab) = self.investigation_mut() {
            if matches!(
                tab.dialog,
                Some(Dialog::Menu {
                    target: MenuTarget::SavedSearches,
                    ..
                })
            ) {
                tab.dialog = None;
                self.investigation_run_saved_search(label, outcome);
                return true;
            }
        }
        // Why before the host-only guard below: downloading works in every
        // location, so it must not say "not available inside ...".
        if label == DOWNLOAD_ITEM {
            if let Some(tab) = self.investigation_mut() {
                tab.dialog = None;
            }
            self.investigation_download_prompt(outcome);
            return true;
        }
        let Some(tab) = self.investigation_mut() else {
            return false;
        };
        // Taken before the menu closes: creating and pasting from empty tree
        // space act on the root, not on the row that happens to be selected.
        let at_root = matches!(
            tab.dialog,
            Some(Dialog::Menu {
                target: MenuTarget::Tree,
                ..
            })
        );
        tab.dialog = None;
        // Kept in the menu and on their keys, but never sent to a server that
        // would act on the host: the notice says where it does not work.
        if HOST_ONLY.contains(&label) {
            if let Some(location) = tab.browser.location.as_ref() {
                tab.notice = unavailable_notice(location);
                outcome.repaint = true;
                return true;
            }
        }
        match label {
            NEW_INVESTIGATION => {
                let workspace = self.workspace_action_id();
                self.open_file_viewer_for(workspace, outcome);
            }
            CHANGE_ROOT => {
                let root = tab.browser.root.clone().unwrap_or_default();
                tab.dialog = Some(Dialog::Input {
                    title: "root".into(),
                    input: TextEditor::new(&root, true),
                    purpose: InputPurpose::Root,
                    sources: Vec::new(),
                });
            }
            TOGGLE_DETAILS => self.workbench.hide_details = !self.workbench.hide_details,
            COPY_PATH => {
                if let Some(path) = tab.paths().first() {
                    outcome
                        .actions
                        .push(ClientShellAction::ClipboardWrite(path.as_bytes().to_vec()));
                    tab.notice = format!("copied {path}");
                }
            }
            SEND_PATH => {
                if let Some(path) = tab.paths().first().cloned() {
                    let boot = tab.boot.clone();
                    let target = self.file_viewer_send_target();
                    if let Some(tab) = self.investigation_mut() {
                        match target {
                            Ok(pane) => tab.dialog = Some(Dialog::Send { path, pane, boot }),
                            Err(notice) => tab.notice = notice,
                        }
                    }
                }
            }
            EDIT_FILE => self.investigation_open_file(OpenFileMode::Editor, outcome),
            PREVIEW_IN_BROWSER => self.investigation_preview(at_root, outcome),
            VIEW_FILE => self.investigation_open_file(OpenFileMode::Pager, outcome),
            COPY_FILES | CUT_FILES if tab.paths().is_empty() => {
                tab.notice = "select a file or folder first".into();
            }
            COPY_FILES | CUT_FILES => {
                self.workbench.clipboard = Some(FileClipboard {
                    endpoint: tab.endpoint.clone(),
                    boot: tab.boot.clone(),
                    paths: tab.paths(),
                    cut: label == CUT_FILES,
                });
            }
            PASTE_FILES => self.investigation_paste(at_root, outcome),
            RENAME => {
                if let Some(path) = tab.paths().first() {
                    tab.dialog = Some(Dialog::Input {
                        title: "rename / move to absolute path".into(),
                        input: TextEditor::new(path, true),
                        purpose: InputPurpose::Operation(FileOperation::Move),
                        sources: vec![path.clone()],
                    });
                }
            }
            NEW_FILE | NEW_DIRECTORY => {
                let root = destination_dir(&tab.browser, at_root);
                tab.dialog = Some(Dialog::Input {
                    title: if label == NEW_FILE {
                        "new file: absolute path"
                    } else {
                        "new directory: absolute path"
                    }
                    .into(),
                    input: TextEditor::new(&format!("{}/", root.trim_end_matches('/')), false),
                    purpose: InputPurpose::Operation(if label == NEW_FILE {
                        FileOperation::CreateFile
                    } else {
                        FileOperation::CreateDirectory
                    }),
                    sources: Vec::new(),
                });
            }
            TRASH | DELETE => {
                let paths = tab.paths();
                if !paths.is_empty() {
                    self.investigation_plan_operation(
                        operation_params(
                            if label == TRASH {
                                FileOperation::Trash
                            } else {
                                FileOperation::Delete
                            },
                            paths,
                            None,
                        ),
                        outcome,
                    );
                }
            }
            PREVIEW_REPLACEMENT => self.investigation_prepare_replace(outcome),
            UNDO_REPLACEMENT => self.investigation_apply_replace(true, outcome),
            TOGGLE_REGEX => {
                tab.regex = !tab.regex;
                tab.schedule_search();
            }
            SAVE_SEARCH => {
                if tab.query.as_str().trim().is_empty() {
                    tab.notice = "type a search before saving it".into();
                } else {
                    tab.dialog = Some(Dialog::Input {
                        title: "Save search as".into(),
                        input: TextEditor::default(),
                        purpose: InputPurpose::SaveSearch,
                        sources: Vec::new(),
                    });
                }
            }
            SAVED_SEARCHES => self.investigation_open_saved_searches(),
            TOGGLE_CASE => {
                tab.case_sensitive = !tab.case_sensitive;
                tab.schedule_search();
            }
            TOGGLE_WHOLE_WORD => {
                tab.whole_word = !tab.whole_word;
                tab.schedule_search();
            }
            INCLUDE_IGNORED => {
                tab.ignored = !tab.ignored;
                tab.schedule_search();
            }
            SHOW_IGNORED => {
                tab.browser.show_ignored = !tab.browser.show_ignored;
                tab.browser.rebuild(true);
            }
            CLOSE_INVESTIGATION => {
                if let Some(index) = self.workbench.active {
                    self.workbench.tabs.remove(index);
                    self.workbench.active = None;
                    self.hide_files();
                }
            }
            SHOW_FULL_SCREEN => {
                self.workbench.placement.presentation = FilesPresentation::Full;
                self.remember_files_placement();
                outcome.repaint = true;
            }
            SHOW_SPLIT => {
                self.workbench.placement.presentation = FilesPresentation::Split;
                self.workbench.placement.reset_narrow();
                self.remember_files_placement();
                outcome.repaint = true;
            }
            // Why also switch to split: a dock only shows in split, so
            // choosing one from full screen would otherwise do nothing.
            DOCK_LEFT | DOCK_RIGHT | DOCK_BOTTOM | DOCK_SIDEBAR => {
                self.workbench.placement.dock = match label {
                    DOCK_LEFT => FilesDock::Left,
                    DOCK_RIGHT => FilesDock::Right,
                    DOCK_SIDEBAR => FilesDock::Sidebar,
                    _ => FilesDock::Bottom,
                };
                self.workbench.placement.presentation = FilesPresentation::Split;
                self.workbench.placement.reset_narrow();
                self.remember_files_placement();
                // Why stated: moving the dock can keep the surface size, so
                // the resize check would not ask for a redraw.
                outcome.repaint = true;
            }
            TOGGLE_FILE_MATCHES => {
                if let Some(found) = tab.matches.get(tab.selected_match) {
                    let indexes: Vec<_> = tab
                        .matches
                        .iter()
                        .enumerate()
                        .filter(|(_, m)| m.path == found.path)
                        .map(|(i, _)| i)
                        .collect();
                    let include = indexes.iter().all(|i| tab.omitted.contains(i));
                    for index in indexes {
                        if include {
                            tab.omitted.remove(&index);
                        } else {
                            tab.omitted.insert(index);
                        }
                    }
                }
            }
            REFRESH_SEARCH => tab.schedule_search(),
            REFRESH_FILES => self.refresh_investigation_files(),
            OPEN_AS_ROOT => match tab.root_candidate() {
                Some(root) => {
                    self.change_file_viewer_root(root, None, outcome);
                }
                None => tab.notice = "select a file or folder to open as root".into(),
            },
            _ => return false,
        }
        self.persist_chrome_preferences(outcome);
        outcome.repaint = true;
        true
    }
    /// Asks where on this machine to save the selected entries (D1). The
    /// checks are the ones `start_download` repeats (the capability aside), so
    /// a refusal reads the same wherever it comes from.
    pub(in crate::client::shell) fn investigation_download_prompt(
        &mut self,
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        let folder = self.download_dir.clone();
        let may_send = self.endpoint_may_send_files();
        let Some(tab) = self.investigation_mut() else {
            return;
        };
        let paths = tab.paths();
        if paths.is_empty() {
            return;
        }
        if !may_send {
            tab.notice = "this server cannot send files; update Herdr there".into();
            return;
        }
        if let Err(refusal) = crate::download::local::check_selection(&paths) {
            tab.notice = refusal;
            return;
        }
        tab.notice = String::new();
        let noun = if paths.len() == 1 { "item" } else { "items" };
        tab.dialog = Some(Dialog::Input {
            title: format!("download {} {noun} to", paths.len()),
            input: TextEditor::new(&folder, true),
            purpose: InputPurpose::Download,
            sources: paths,
        });
    }
    /// Asks where to paste the copied or cut files: the root when `at_root`,
    /// else the selected folder or the root.
    pub(in crate::client::shell) fn investigation_paste(
        &mut self,
        at_root: bool,
        _outcome: &mut ClientShellInput,
    ) {
        let Some(tab) = self.investigation() else {
            return;
        };
        if let Some(location) = tab.browser.location.clone() {
            if let Some(tab) = self.investigation_mut() {
                tab.notice = unavailable_notice(&location);
            }
            return;
        }
        let Some(clipboard) = self.workbench.clipboard.as_ref() else {
            return;
        };
        if clipboard.endpoint != tab.endpoint || clipboard.boot != tab.boot {
            if let Some(tab) = self.investigation_mut() {
                tab.notice =
                    "copy/move is limited to the same host connection; select the source again"
                        .into();
            }
            return;
        }
        let root = destination_dir(&tab.browser, at_root);
        let sources = clipboard.paths.clone();
        let operation = if clipboard.cut {
            FileOperation::Move
        } else {
            FileOperation::Copy
        };
        if let Some(tab) = self.investigation_mut() {
            tab.dialog = Some(Dialog::Input {
                title: "paste destination: absolute directory".into(),
                input: TextEditor::new(&root, true),
                purpose: InputPurpose::Operation(operation),
                sources,
            });
        }
    }
    pub(in crate::client::shell) fn investigation_plan_operation(
        &mut self,
        params: FilesOperateParams,
        outcome: &mut ClientShellInput,
    ) {
        let Some(tab) = self.investigation_mut() else {
            return;
        };
        if let Some(location) = tab.browser.location.as_ref() {
            tab.notice = unavailable_notice(location);
            return;
        }
        if tab.operation_pending {
            return;
        }
        let id = tab.id;
        tab.operation_pending = true;
        let sent = self.push_endpoint_method_with_kind(
            Method::FilesPlan(params.clone()),
            PendingEndpointKind::Investigation(FileRequest::Plan { id, params }),
            outcome,
        );
        if !sent {
            if let Some(tab) = self.investigation_mut() {
                tab.operation_pending = false;
            }
        }
    }
    pub(in crate::client::shell) fn investigation_execute_operation(
        &mut self,
        mut params: FilesOperateParams,
        outcome: &mut ClientShellInput,
    ) {
        let Some(tab) = self.investigation_mut() else {
            return;
        };
        if let Some(location) = tab.browser.location.as_ref() {
            tab.notice = unavailable_notice(location);
            return;
        }
        if tab.operation_pending {
            return;
        }
        params.confirmed = true;
        let id = tab.id;
        tab.operation_pending = true;
        tab.dialog = None;
        let sent = self.push_endpoint_method_with_kind(
            Method::FilesOperate(params),
            PendingEndpointKind::Investigation(FileRequest::Operate { id }),
            outcome,
        );
        if !sent {
            if let Some(tab) = self.investigation_mut() {
                tab.operation_pending = false;
            }
        }
    }
    pub(in crate::client::shell) fn investigation_prepare_replace(
        &mut self,
        outcome: &mut ClientShellInput,
    ) {
        let Some(tab) = self.investigation_mut() else {
            return;
        };
        if let Some(location) = tab.browser.location.as_ref() {
            tab.notice = unavailable_notice(location);
            return;
        }
        if !tab.search_ready || tab.search_due.is_some() || tab.searching || tab.operation_pending {
            tab.notice = "wait for a current search before replacing".into();
            return;
        }
        let paths: std::collections::BTreeSet<_> = tab
            .matches
            .iter()
            .enumerate()
            .filter(|(i, _)| !tab.omitted.contains(i))
            .map(|(_, m)| m.path.clone())
            .collect();
        if paths.len() > 1000 {
            tab.notice = "narrow the search to at most 1000 files".into();
            return;
        }
        tab.plan.clear();
        tab.dialog = Some(Dialog::Replace { scroll: 0 });
        tab.prepare_queue = paths.into_iter().collect();
        tab.prepare_pending = 0;
        tab.prepare_generation = tab.prepare_generation.wrapping_add(1);
        self.pump_investigation_prepare(outcome);
    }
    pub(in crate::client::shell) fn investigation_apply_replace(
        &mut self,
        undo: bool,
        outcome: &mut ClientShellInput,
    ) {
        let Some(tab) = self.investigation_mut() else {
            return;
        };
        if let Some(location) = tab.browser.location.as_ref() {
            tab.notice = unavailable_notice(location);
            return;
        }
        if tab.operation_pending || tab.prepare_pending > 0 || !tab.prepare_queue.is_empty() {
            return;
        }
        let changes = if undo {
            tab.undo.clone()
        } else {
            tab.plan.iter().map(|p| p.after.clone()).collect()
        };
        if changes.is_empty() {
            tab.notice = "no changes to apply".into();
            return;
        }
        let originals = if undo {
            Vec::new()
        } else {
            tab.plan.iter().map(|p| p.before.clone()).collect()
        };
        let id = tab.id;
        tab.operation_pending = true;
        let sent = self.push_endpoint_method_with_kind(
            Method::FilesReplace(FilesReplaceParams { changes }),
            PendingEndpointKind::Investigation(FileRequest::Replace {
                id,
                originals,
                undo,
            }),
            outcome,
        );
        if !sent {
            if let Some(tab) = self.investigation_mut() {
                tab.operation_pending = false;
            }
        }
    }
    /// Opens the selected file, or a match at its line, over the focused pane.
    pub(in crate::client::shell) fn investigation_open_file(
        &mut self,
        mode: OpenFileMode,
        outcome: &mut ClientShellInput,
    ) {
        if self.workbench.editor_opening {
            return;
        }
        let Some(tab) = self.investigation() else {
            return;
        };
        let Some((path, line)) = tab.target() else {
            return;
        };
        let id = tab.id;
        let workspace_id = tab.browser.workspace_id.clone();
        let offhost_pane = if tab.browser.location.is_some() {
            // Only the focused pane can host the overlay, and it must be in the
            // tab's location: the editor opens there.
            match self.file_viewer_send_target() {
                Ok(pane_id) => Some(pane_id),
                Err(notice) => {
                    if let Some(tab) = self.investigation_mut() {
                        tab.notice = notice;
                    }
                    return;
                }
            }
        } else {
            None
        };
        let method = self.open_file_method(offhost_pane, workspace_id, path, line, mode);
        self.workbench.editor_opening = true;
        let sent = self.push_endpoint_method_with_kind(
            method,
            PendingEndpointKind::Investigation(FileRequest::Editor { id }),
            outcome,
        );
        if !sent {
            self.workbench.editor_opening = false;
            self.workbench.terminal_requested = false;
        }
    }

    /// Whether a preview URL opens on this machine: the server listens on
    /// its own loopback, which a browser elsewhere cannot reach.
    pub(in crate::client::shell) fn preview_opens_here(&self) -> bool {
        self.active_endpoint_id.is_local()
            && std::env::var_os(crate::remote::REMOTE_PREFERENCES_ENV_VAR).is_none()
    }

    /// Asks the server to serve the tree root and opens the answer's URL. The
    /// row's file or folder is the first page; empty tree space opens the root.
    pub(in crate::client::shell) fn investigation_preview(
        &mut self,
        at_root: bool,
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        // Why refuse: the server listens on its own loopback, which a browser
        // on another machine cannot reach.
        if !self.preview_opens_here() {
            if let Some(tab) = self.investigation_mut() {
                tab.notice = super::PREVIEW_ELSEWHERE.into();
            }
            return;
        }
        let Some(tab) = self.investigation() else {
            return;
        };
        let Some(root) = tab.browser.root.clone() else {
            return;
        };
        let entry = if at_root {
            None
        } else {
            tab.paths().first().cloned()
        };
        let id = tab.id;
        let pane_id = if tab.browser.location.is_some() {
            match self.file_viewer_send_target() {
                Ok(pane_id) => Some(pane_id),
                Err(notice) => {
                    if let Some(tab) = self.investigation_mut() {
                        tab.notice = notice;
                    }
                    return;
                }
            }
        } else {
            None
        };
        self.push_endpoint_method_with_kind(
            Method::PreviewStart(PreviewStartParams {
                pane_id,
                root,
                entry,
            }),
            PendingEndpointKind::Investigation(FileRequest::Preview { id }),
            outcome,
        );
    }
}

impl ClientShellState {
    /// Puts the tab's search first among the recent ones.
    pub(in crate::client::shell) fn investigation_remember_search(
        &mut self,
        outcome: &mut ClientShellInput,
    ) {
        let Some(tab) = self.investigation_mut() else {
            return;
        };
        tab.recent_at = None;
        let conditions = tab.conditions();
        self.persist_search_memory(|memory| memory.remember(&conditions), outcome);
    }

    /// Shows the recent search one step older or newer in the fields.
    pub(in crate::client::shell) fn investigation_step_recent(&mut self, older: bool) {
        let Some((at, shown)) = self
            .investigation()
            .map(|tab| (tab.recent_at, tab.conditions()))
        else {
            return;
        };
        let next = self.search_memory.step_recent(at, &shown, older);
        let conditions = next.and_then(|index| self.search_memory.recent.get(index).cloned());
        let Some(tab) = self.investigation_mut() else {
            return;
        };
        tab.recent_at = next;
        // Why the fields stay when stepping past the newest: what was typed
        // before stepping is not kept, and clearing it would lose the last
        // search shown.
        if let Some(conditions) = conditions {
            tab.apply_conditions(&conditions);
        }
    }

    pub(in crate::client::shell) fn investigation_save_search(
        &mut self,
        name: &str,
        outcome: &mut ClientShellInput,
    ) {
        let Some(conditions) = self.investigation().map(Investigation::conditions) else {
            return;
        };
        let Some(tab) = self.investigation_mut() else {
            return;
        };
        if name.trim().is_empty() {
            tab.notice = "a saved search needs a name".into();
            return;
        }
        tab.notice = format!("saved search \"{}\"", name.trim());
        self.persist_search_memory(
            |memory| {
                memory.save(name, &conditions);
            },
            outcome,
        );
    }

    fn investigation_open_saved_searches(&mut self) {
        self.reload_search_memory();
        let names: Vec<String> = self
            .search_memory
            .saved
            .iter()
            .map(|kept| kept.name.clone())
            .collect();
        let Some(tab) = self.investigation_mut() else {
            return;
        };
        if names.is_empty() {
            tab.notice = "no saved searches yet".into();
            return;
        }
        tab.saved_searches = names;
        tab.notice = "Enter runs · Del forgets".into();
        tab.dialog = Some(Dialog::menu(
            MenuTarget::SavedSearches,
            MenuPlacement::Header,
        ));
    }

    fn investigation_run_saved_search(&mut self, name: &str, outcome: &mut ClientShellInput) {
        let Some(conditions) = self.search_memory.named(name).cloned() else {
            return;
        };
        let Some(tab) = self.investigation_mut() else {
            return;
        };
        tab.apply_conditions(&conditions);
        tab.focus = Focus::Results;
        tab.notice = String::new();
        self.investigation_remember_search(outcome);
    }

    pub(in crate::client::shell) fn investigation_forget_saved_search(
        &mut self,
        name: Option<String>,
        outcome: &mut ClientShellInput,
    ) {
        let Some(name) = name else {
            return;
        };
        self.persist_search_memory(|memory| memory.forget(&name), outcome);
        let Some(tab) = self.investigation_mut() else {
            return;
        };
        tab.saved_searches.retain(|kept| *kept != name);
        if tab.saved_searches.is_empty() {
            tab.dialog = None;
            tab.notice = "no saved searches yet".into();
        } else if let Some(Dialog::Menu { selected, .. }) = tab.dialog.as_mut() {
            *selected = (*selected).min(tab.saved_searches.len() - 1);
        }
        outcome.repaint = true;
    }
}
