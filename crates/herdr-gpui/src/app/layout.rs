//! Tabs, panes and spaces: creating, splitting, closing, and the terminal events.

use super::*;

impl HerdrApp {
    pub(super) fn toggle_layer(
        &mut self,
        _: &ToggleLayer,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.model.layer = match self.model.layer {
            Layer::Spaces => Layer::Files,
            Layer::Files => Layer::Spaces,
        };
        cx.notify();
    }

    pub(super) fn focus_search(
        &mut self,
        _: &FocusSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.model.layer = Layer::Files;
        self.layouts.layer_pick.clear();
        self.search_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Closes a document tab; one with unsaved edits asks for a second
    /// press first, since closing drops the edits.
    pub(super) fn close_document(&mut self, path: &str) {
        if self.model.close_document_guarded(
            path,
            &mut self.close_guard,
            std::time::Instant::now(),
            CLOSE_CONFIRM,
        ) {
            self.editors.remove(path);
        } else {
            self.model.status = format!(
                "{} has unsaved changes; close again to discard them",
                path.rsplit('/').next().unwrap_or(path)
            );
        }
    }

    /// Closes the file tabs `scope` names around `keep`, keeping the
    /// documents with unsaved edits open and saying so.
    pub(super) fn close_file_tabs(
        &mut self,
        keep: &crate::model::FileTab,
        scope: crate::model::CloseScope,
    ) {
        let closed = self.model.close_file_tabs(keep, scope);
        for path in &closed.documents {
            self.editors.remove(path);
        }
        if !closed.unsaved.is_empty() {
            let names: Vec<&str> = closed
                .unsaved
                .iter()
                .map(|path| path.rsplit('/').next().unwrap_or(path))
                .collect();
            self.model.status = format!("{} left open: unsaved changes", names.join(", "));
        }
    }

    pub(super) fn close_tab(&mut self, _: &CloseTab, _window: &mut Window, cx: &mut Context<Self>) {
        match self.model.main_tab() {
            MainTab::Document(path) => self.close_document(&path),
            MainTab::Search => {
                self.cancel_search();
                self.model.main = None;
            }
            MainTab::Preview(path) => self.model.close_preview(&path),
            MainTab::Diff(path) => {
                self.model.diffs.remove(&path);
                self.model.main = Some(MainTab::Document(path));
            }
            MainTab::Memo => self.model.close_memo(),
            MainTab::Terminals => {}
        }
        cx.notify();
    }

    /// The pane actions and typing go to: the one last clicked until the
    /// server reports its focus, else the server's focused pane.
    pub(super) fn focused_pane(&self) -> Option<String> {
        self.model.input_pane()
    }

    /// Sends typed or pasted input to the server's popup while one is open,
    /// else to the focused pane.
    pub(super) fn send_input(&mut self, events: Vec<ClientPaneInputEvent>, cx: &App) {
        if let Some(terminal_id) = self.terminal.read(cx).popup_terminal() {
            self.send(ClientMessage::ClientShellPopupInput {
                terminal_id,
                events,
            });
        } else if let Some(pane_id) = self.focused_pane() {
            self.send(ClientMessage::ClientShellPaneInput { pane_id, events });
        }
    }

    pub(super) fn layout_request(&mut self, method: Option<Method>, cx: &mut Context<Self>) {
        if let Some(method) = method {
            self.model.main = Some(MainTab::Terminals);
            self.request(method, Pending::Ignore);
        }
        cx.notify();
    }

    pub(super) fn new_tab(&mut self, _: &NewTab, _window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self
            .model
            .snapshot
            .as_ref()
            .and_then(|s| s.focused_workspace_id.clone());
        let inherit = self.link().advertises("tab.create_inherit");
        let method = workspace
            .as_deref()
            .and_then(|workspace| requests::new_tab(workspace, inherit));
        self.layout_request(method, cx);
    }

    pub(super) fn split_right(
        &mut self,
        _: &SplitRight,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inherit = self.link().advertises("pane.split_inherit");
        let method = self
            .focused_pane()
            .and_then(|pane| requests::split(&pane, false, inherit));
        self.layout_request(method, cx);
    }

    pub(super) fn split_down(
        &mut self,
        _: &SplitDown,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inherit = self.link().advertises("pane.split_inherit");
        let method = self
            .focused_pane()
            .and_then(|pane| requests::split(&pane, true, inherit));
        self.layout_request(method, cx);
    }

    /// Closes the focused pane on a second press within `CLOSE_CONFIRM`.
    /// Why asked twice: closing ends the pane's process, and the chord sits
    /// beside the copy and paste chords.
    pub(super) fn close_pane(
        &mut self,
        _: &ClosePane,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        if self.confirm_close(
            &format!("pane:{pane}"),
            "press Ctrl+Shift+X again to close the pane",
        ) {
            self.layout_request(requests::close_pane(&pane), cx);
        }
        cx.notify();
    }

    /// Whether this press confirms closing `target`; the first press only
    /// says how to confirm.
    pub(super) fn confirm_close(&mut self, target: &str, ask: &str) -> bool {
        let confirmed = self
            .close_guard
            .press(target, std::time::Instant::now(), CLOSE_CONFIRM);
        self.model.status = if confirmed {
            String::new()
        } else {
            ask.to_owned()
        };
        confirmed
    }

    pub(super) fn close_terminal_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        if self.confirm_close(&format!("tab:{tab_id}"), "click × again to close the tab") {
            self.layout_request(requests::close_tab(tab_id), cx);
        }
        cx.notify();
    }

    pub(super) fn close_space(&mut self, workspace_id: &str, cx: &mut Context<Self>) {
        if self.confirm_close(
            &format!("space:{workspace_id}"),
            "click × again to close the space and its terminals",
        ) {
            if let Some(method) = requests::close_space(workspace_id) {
                self.request(method, Pending::Ignore);
            }
        }
        cx.notify();
    }

    pub(super) fn new_space(&mut self, _: &NewSpace, _window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.model.snapshot.as_ref().and_then(|snapshot| {
            let focused = snapshot.focused_workspace_id.as_deref()?;
            snapshot
                .workspaces
                .iter()
                .find(|w| w.workspace_id == focused)
                .map(|w| w.new_workspace_cwd.clone())
        });
        let method = cwd.as_deref().and_then(requests::new_space);
        self.layout_request(method, cx);
    }

    pub(super) fn on_terminal(
        &mut self,
        _terminal: &Entity<TerminalPane>,
        event: &TerminalEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::debug!("terminal event {event:?}");
        match event {
            TerminalEvent::Input(input) => self.send_input(vec![input.clone()], cx),
            // Why dropped: a server popup is modal, and the panes under it
            // must not take clicks meant for it.
            TerminalEvent::PointerInput { .. }
            | TerminalEvent::Pressed { .. }
            | TerminalEvent::Wheel { .. }
                if self.terminal.read(cx).popup_terminal().is_some() => {}
            TerminalEvent::PointerInput { column, row, event } => {
                let ClientPaneInputEvent::Mouse {
                    kind, modifiers, ..
                } = event
                else {
                    return;
                };
                let target = self.model.surface.as_ref().and_then(|surface| {
                    requests::pointer_target(
                        &surface.panes,
                        self.pointer_pane.as_deref(),
                        *column,
                        *row,
                        *kind,
                    )
                    .map(|(pane, col, row)| (pane.pane_id.clone(), col, row))
                });
                self.pointer_pane = match kind {
                    ClientMouseKind::Down(_) => target.as_ref().map(|(pane, ..)| pane.clone()),
                    ClientMouseKind::Up(_) => None,
                    _ => self.pointer_pane.take(),
                };
                if let Some((pane_id, col, row)) = target {
                    self.send(ClientMessage::ClientShellPaneInput {
                        pane_id,
                        events: vec![mouse_event(*kind, col, row, *modifiers)],
                    });
                }
            }
            TerminalEvent::Pressed { column, row } => {
                let target = self
                    .model
                    .surface
                    .as_ref()
                    .and_then(|surface| requests::pane_at(&surface.panes, *column, *row))
                    .filter(|pane| !pane.focused)
                    .map(|pane| pane.pane_id.clone());
                if let Some(pane_id) = target {
                    self.model.request_focus(&pane_id);
                    self.request(requests::focus_pane(&pane_id), Pending::FocusPane(pane_id));
                }
            }
            TerminalEvent::Wheel { column, row, up } => {
                let Some(pane) = self
                    .model
                    .surface
                    .as_ref()
                    .and_then(|surface| requests::pane_at(&surface.panes, *column, *row))
                    .cloned()
                else {
                    return;
                };
                match requests::wheel(&pane, *up) {
                    requests::Wheel::Forward => {
                        let kind = if *up {
                            ClientMouseKind::ScrollUp
                        } else {
                            ClientMouseKind::ScrollDown
                        };
                        self.send(ClientMessage::ClientShellPaneInput {
                            pane_id: pane.pane_id.clone(),
                            events: vec![mouse_event(
                                kind,
                                column.saturating_sub(pane.inner_rect.x),
                                row.saturating_sub(pane.inner_rect.y),
                                0,
                            )],
                        });
                    }
                    requests::Wheel::Scroll(method) => self.request(*method, Pending::Ignore),
                    requests::Wheel::Nothing => {}
                }
            }
            TerminalEvent::Resized => self.send_resize(cx),
            TerminalEvent::SplitRatio { path, ratio } => {
                self.split_next = Some((path.clone(), *ratio));
                self.send_split_ratio();
            }
            TerminalEvent::WordAt { pane_id, point } => self.select_word(pane_id, *point),
            TerminalEvent::Menu { position } => {
                let items = self.pane_menu(cx);
                self.open_menu(*position, items, cx);
            }
            TerminalEvent::LinkAt {
                pane_id,
                column,
                row,
            } => self.open_link(pane_id, *column, *row),
            TerminalEvent::LinkHover(probe) => {
                self.link_probe = Some(probe.clone());
                self.resolve_next_link();
            }
            TerminalEvent::Copy(params) => {
                self.request(
                    Method::PaneSelectionRead(params.clone()),
                    Pending::CopySelection,
                );
            }
        }
    }

    /// Sends the latest dragged split ratio once the previous one is
    /// answered. Why not every step: a fast drag would queue dozens of
    /// layout changes behind each other.
    pub(super) fn send_split_ratio(&mut self) {
        if self
            .link()
            .pending
            .values()
            .any(|pending| matches!(pending, Pending::SplitRatio))
        {
            return;
        }
        let Some((path, ratio)) = self.split_next.take() else {
            return;
        };
        let tab_id = self
            .model
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.focused_tab_id.clone());
        self.request(
            Method::LayoutSetSplitRatio(LayoutSetSplitRatioParams {
                tab_id,
                pane_id: None,
                path,
                ratio,
            }),
            Pending::SplitRatio,
        );
    }
}
