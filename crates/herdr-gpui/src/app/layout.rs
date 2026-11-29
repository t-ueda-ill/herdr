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
            MainTab::Terminals => {}
        }
        cx.notify();
    }

    pub(super) fn focused_pane(&self) -> Option<String> {
        self.model.snapshot.as_ref()?.focused_pane_id.clone()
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
            TerminalEvent::Input(input) => {
                if let Some(pane_id) = self
                    .model
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.focused_pane_id.clone())
                {
                    self.send(ClientMessage::ClientShellPaneInput {
                        pane_id,
                        events: vec![input.clone()],
                    });
                }
            }
            TerminalEvent::PointerInput { column, row, event } => {
                let Some(pane) = self
                    .model
                    .surface
                    .as_ref()
                    .and_then(|surface| requests::pane_at(&surface.panes, *column, *row))
                    .filter(|pane| pane.mouse_reporting)
                    .cloned()
                else {
                    return;
                };
                if let ClientPaneInputEvent::Mouse {
                    kind, modifiers, ..
                } = event
                {
                    let local = mouse_event(
                        *kind,
                        column - pane.inner_rect.x,
                        row - pane.inner_rect.y,
                        *modifiers,
                    );
                    self.send(ClientMessage::ClientShellPaneInput {
                        pane_id: pane.pane_id,
                        events: vec![local],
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
                    self.request(requests::focus_pane(&pane_id), Pending::Ignore);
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
