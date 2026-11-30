//! Moving between, resizing, swapping and zooming panes; reordering tabs
//! and spaces; pane names, scrollback, right clicks, links, words and the
//! server's custom commands.

use super::*;
use crate::requests::Direction;

impl HerdrApp {
    pub(super) fn focus_toward(&mut self, direction: Direction, cx: &mut Context<Self>) {
        self.layout_request(requests::focus_direction(direction), cx);
    }

    pub(super) fn grow_toward(&mut self, direction: Direction, cx: &mut Context<Self>) {
        self.layout_request(requests::resize_pane(direction), cx);
    }

    pub(super) fn swap_toward(&mut self, direction: Direction, cx: &mut Context<Self>) {
        self.layout_request(requests::swap_pane(direction), cx);
    }

    pub(super) fn toggle_zoom(&mut self, _: &ZoomPane, _: &mut Window, cx: &mut Context<Self>) {
        self.layout_request(requests::toggle_zoom(), cx);
    }

    pub(super) fn edit_scrollback(&mut self, cx: &mut Context<Self>) {
        let method = self
            .focused_pane()
            .and_then(|pane| requests::edit_scrollback(&pane));
        self.layout_request(method, cx);
    }

    pub(super) fn right_click_to_program(&mut self, program: bool, cx: &mut Context<Self>) {
        if let Some(method) = self
            .focused_pane()
            .and_then(|pane| requests::right_click_to_program(&pane, program))
        {
            self.request(method, Pending::Ignore);
            self.model.status = if program {
                "right clicks go to the pane's program".into()
            } else {
                "right clicks go to herdr".into()
            };
        }
        cx.notify();
    }

    /// The focused pane's name, for renaming it.
    pub(super) fn focused_pane_label(&self) -> Option<(String, String)> {
        let snapshot = self.model.snapshot.as_ref()?;
        let pane_id = snapshot.focused_pane_id.clone()?;
        let label = snapshot
            .panes
            .iter()
            .find(|pane| pane.pane_id == pane_id)
            .and_then(|pane| pane.label.clone())
            .unwrap_or_default();
        Some((pane_id, label))
    }

    /// Moves the shown tab `delta` places among its space's tabs.
    pub(super) fn move_tab_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(snapshot) = self.model.snapshot.as_ref() else {
            return;
        };
        let (Some(workspace), Some(tab)) = (
            snapshot.focused_workspace_id.as_deref(),
            snapshot.focused_tab_id.clone(),
        ) else {
            return;
        };
        let tabs: Vec<_> = snapshot
            .tabs
            .iter()
            .filter(|t| t.workspace_id == workspace)
            .collect();
        let Some(index) = tabs.iter().position(|t| t.tab_id == tab) else {
            return;
        };
        let target = index.saturating_add_signed(delta).min(tabs.len() - 1);
        if target != index {
            if let Some(method) = requests::move_tab(&tab, target) {
                self.request(method, Pending::Ignore);
            }
        }
        cx.notify();
    }

    /// Moves the shown space `delta` places in the space list.
    pub(super) fn move_space_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(snapshot) = self.model.snapshot.as_ref() else {
            return;
        };
        let Some(workspace) = snapshot.focused_workspace_id.clone() else {
            return;
        };
        let Some(index) = snapshot
            .workspaces
            .iter()
            .position(|w| w.workspace_id == workspace)
        else {
            return;
        };
        let target = index
            .saturating_add_signed(delta)
            .min(snapshot.workspaces.len() - 1);
        if target != index {
            if let Some(method) = requests::move_space(&workspace, target) {
                self.request(method, Pending::Ignore);
            }
        }
        cx.notify();
    }

    pub(super) fn reload_config(&mut self, cx: &mut Context<Self>) {
        if let Some(method) = requests::reload_config() {
            self.request(method, Pending::Ignore);
            self.model.status = "asked the server to reload its configuration".into();
        }
        cx.notify();
    }

    /// Runs a custom command where the reader is: the focused space, tab
    /// and pane.
    /// Runs the custom command bound to this key, before the terminal sees
    /// it. Why only while the terminal holds the keys: in an editor or a
    /// field the same key is text the person is typing.
    pub(super) fn custom_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.is_held
            || event.keystroke.is_modifier_key()
            || !self.terminal.read(cx).focus_handle(cx).is_focused(window)
        {
            return;
        }
        use crate::model::PrefixStep;
        let step = self
            .model
            .snapshot
            .as_ref()
            .map(|snapshot| {
                crate::model::prefix_step(self.prefix_armed, snapshot, &event.keystroke)
            })
            .unwrap_or(PrefixStep::Pass);
        if step != PrefixStep::Pass {
            self.prefix_armed = step == PrefixStep::Arm;
            cx.notify();
        }
        match step {
            PrefixStep::Pass => {}
            // Why left to propagate: the terminal sends the key as typed.
            PrefixStep::Literal => return,
            PrefixStep::Arm | PrefixStep::Drop => {
                cx.stop_propagation();
                return;
            }
            PrefixStep::Unsupported(action) => {
                cx.stop_propagation();
                self.model.status = format!("{action:?} is not available in this window");
                return;
            }
            PrefixStep::Run(command) => {
                cx.stop_propagation();
                self.run_command(command, window, cx);
                return;
            }
        }
        let Some(command_id) = self
            .model
            .snapshot
            .as_ref()
            .and_then(|snapshot| crate::model::custom_command_for(snapshot, &event.keystroke))
        else {
            return;
        };
        cx.stop_propagation();
        self.invoke_custom(&command_id, cx);
    }

    pub(super) fn invoke_custom(&mut self, command_id: &str, cx: &mut Context<Self>) {
        let Some(snapshot) = self.model.snapshot.as_ref() else {
            return;
        };
        if let Some(method) = requests::invoke_command(
            command_id,
            snapshot.focused_workspace_id.as_deref(),
            snapshot.focused_tab_id.as_deref(),
            snapshot.focused_pane_id.as_deref(),
        ) {
            self.request(method, Pending::Ignore);
        }
        cx.notify();
    }

    /// Selects the word around a point of a pane: first finds where it
    /// starts, then, from the answer, where it ends.
    pub(super) fn select_word(&mut self, pane_id: &str, point: (u32, u16)) {
        let Some(revision) = self.pane_revision(pane_id) else {
            return;
        };
        // Why one column past the point: from a word's first letter the
        // motion would otherwise jump to the word before.
        if let Some(method) =
            requests::word_motion(pane_id, point.0, point.1.saturating_add(1), false, revision)
        {
            self.request(
                method,
                Pending::WordStart {
                    pane_id: pane_id.to_owned(),
                    point,
                },
            );
        }
    }

    pub(super) fn pane_revision(&self, pane_id: &str) -> Option<u64> {
        self.model
            .surface
            .as_ref()?
            .panes
            .iter()
            .find(|pane| pane.pane_id == pane_id)
            .map(|pane| pane.content_revision)
    }

    pub(super) fn finish_word(
        &mut self,
        pane_id: String,
        point: (u32, u16),
        start: Option<(u32, u16)>,
        result: ResponseResult,
        cx: &mut Context<Self>,
    ) {
        let ResponseResult::PaneCopyMotion { cursor, .. } = result else {
            return;
        };
        let found = (cursor.row, cursor.col);
        match start {
            None => {
                let Some(revision) = self.pane_revision(&pane_id) else {
                    return;
                };
                // Why one column before the point: from a word's last
                // letter the motion would otherwise jump to the next word.
                if let Some(method) = requests::word_motion(
                    &pane_id,
                    point.0,
                    point.1.saturating_sub(1),
                    true,
                    revision,
                ) {
                    self.request(
                        method,
                        Pending::WordEnd {
                            pane_id,
                            point,
                            start: found,
                        },
                    );
                }
            }
            Some(start) => {
                // Why kept to the point's row: a motion that ran to another
                // row found no word around the point.
                let start = if start.0 == point.0 && start.1 <= point.1 {
                    start
                } else {
                    point
                };
                let end = if found.0 == point.0 && found.1 >= point.1 {
                    found
                } else {
                    point
                };
                self.terminal.update(cx, |terminal, cx| {
                    terminal.set_selection(crate::selection::Selection {
                        pane_id,
                        anchor: start,
                        cursor: end,
                    });
                    cx.notify();
                });
            }
        }
    }

    pub(super) fn move_space_to_top(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.model.snapshot.as_ref() else {
            return;
        };
        let (Some(workspace), Some(first)) = (
            snapshot.focused_workspace_id.clone(),
            snapshot.workspaces.first().map(|w| w.workspace_id.clone()),
        ) else {
            return;
        };
        if workspace != first {
            if let Some(method) = requests::move_spaces(&[workspace], Some(&first)) {
                self.request(method, Pending::Ignore);
            }
        }
        cx.notify();
    }

    /// Searches a pane's text for `query`, up from `from` or from the
    /// bottom of its scrollback.
    pub(super) fn find_in_pane(
        &mut self,
        pane_id: String,
        query: String,
        from: Option<(u32, u16)>,
    ) {
        let Some(pane) = self
            .model
            .surface
            .as_ref()
            .and_then(|surface| surface.panes.iter().find(|pane| pane.pane_id == pane_id))
        else {
            self.model.status = "the pane is not on screen".into();
            return;
        };
        let bottom = crate::selection::absolute_row(pane.scroll.as_ref(), pane.inner_rect.height);
        let from = from.unwrap_or((bottom, 0));
        if let Some(method) =
            requests::search_pane(&pane_id, &query, from, false, pane.content_revision)
        {
            self.request(method, Pending::PaneSearch { pane_id, query });
        }
    }

    /// Selects the match a pane search found and scrolls the pane to it.
    pub(super) fn show_match(
        &mut self,
        pane_id: String,
        query: String,
        result: ResponseResult,
        cx: &mut Context<Self>,
    ) {
        let ResponseResult::PaneCopySearch {
            matches,
            current,
            total,
            ..
        } = result
        else {
            return;
        };
        let Some(found) = current
            .and_then(|index| matches.get(index as usize))
            .or_else(|| matches.first())
            .cloned()
        else {
            self.model.status = format!("`{query}` not found in the pane");
            cx.notify();
            return;
        };
        self.model.status = format!("{total} matches of `{query}`");
        let start = (found.start.row, found.start.col);
        self.last_find = Some((pane_id.clone(), query, start));
        self.reveal(pane_id, start, (found.end.row, found.end.col), cx);
    }

    /// Scrolls a pane so `start` shows, when it is off screen, and selects
    /// from `start` to `end`.
    fn reveal(
        &mut self,
        pane_id: String,
        start: (u32, u16),
        end: (u32, u16),
        cx: &mut Context<Self>,
    ) {
        let scroll = self
            .model
            .surface
            .as_ref()
            .and_then(|surface| surface.panes.iter().find(|pane| pane.pane_id == pane_id))
            .and_then(|pane| pane.scroll.map(|scroll| (scroll, pane.inner_rect.height)));
        if let Some((scroll, height)) = scroll {
            let top = crate::selection::absolute_row(Some(&scroll), 0);
            let visible = u64::from(start.0) >= u64::from(top)
                && u64::from(start.0) < u64::from(top) + u64::from(height);
            if !visible {
                // Why half a screen up: the row lands mid-pane, with its
                // context above and below.
                let wanted_top = u64::from(start.0).saturating_sub(u64::from(height / 2));
                let offset = scroll
                    .max_offset_from_bottom
                    .saturating_sub(wanted_top)
                    .min(scroll.max_offset_from_bottom);
                self.request(
                    Method::PaneScroll(herdr::api::schema::PaneScrollParams {
                        pane_id: pane_id.clone(),
                        offset_from_bottom: offset,
                    }),
                    Pending::Ignore,
                );
            }
        }
        self.terminal.update(cx, |terminal, cx| {
            terminal.set_selection(crate::selection::Selection {
                pane_id,
                anchor: start,
                cursor: end,
            });
            cx.notify();
        });
    }

    /// The focused pane, where a motion from the current selection starts,
    /// and the pane's content revision.
    fn motion_start(&self, cx: &App) -> Option<(String, (u32, u16), u64)> {
        let pane_id = self.focused_pane()?;
        let surface = self.model.surface.as_ref()?;
        let pane = surface.panes.iter().find(|pane| pane.pane_id == pane_id)?;
        let inner = pane.inner_rect;
        // Why the cursor's row: it is the prompt waiting for input, and a
        // jump from the bottom would first land on it.
        let row = surface
            .frame
            .cursor
            .as_ref()
            .filter(|cursor| cursor.y >= inner.y && cursor.y < inner.y + inner.height)
            .map(|cursor| cursor.y - inner.y)
            .unwrap_or(inner.height.saturating_sub(1));
        let start = crate::selection::absolute_row(pane.scroll.as_ref(), row);
        let from =
            crate::selection::motion_origin(self.terminal.read(cx).selection(), &pane_id, start);
        Some((pane_id, from, pane.content_revision))
    }

    pub(super) fn jump_to_prompt(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some((pane_id, from, revision)) = self.motion_start(cx) else {
            return;
        };
        if let Some(method) = requests::prompt_motion(&pane_id, from, forward, revision) {
            self.request(method, Pending::PromptJump { pane_id });
        }
    }

    /// Selects the prompt row a jump found, so the next jump or a command
    /// output lookup goes on from it.
    pub(super) fn show_prompt(
        &mut self,
        pane_id: String,
        result: ResponseResult,
        cx: &mut Context<Self>,
    ) {
        let ResponseResult::PanePromptMotion { cursor, .. } = result else {
            self.model.status = "no other prompt in the pane".into();
            cx.notify();
            return;
        };
        let width = self
            .model
            .surface
            .as_ref()
            .and_then(|surface| surface.panes.iter().find(|pane| pane.pane_id == pane_id))
            .map(|pane| pane.inner_rect.width)
            .unwrap_or(1);
        self.reveal(
            pane_id,
            (cursor.row, 0),
            (cursor.row, width.saturating_sub(1)),
            cx,
        );
    }

    pub(super) fn select_command_output(&mut self, cx: &mut Context<Self>) {
        let Some((pane_id, from, revision)) = self.motion_start(cx) else {
            return;
        };
        if let Some(method) = requests::command_output(&pane_id, from, revision) {
            self.request(method, Pending::CommandOutput { pane_id });
        }
    }

    pub(super) fn show_command_output(
        &mut self,
        pane_id: String,
        result: ResponseResult,
        cx: &mut Context<Self>,
    ) {
        let ResponseResult::PaneCommandOutputRange { range, .. } = result else {
            self.model.status = "no command output there".into();
            cx.notify();
            return;
        };
        self.reveal(
            pane_id,
            (range.start.row, range.start.col),
            (range.end.row, range.end.col),
            cx,
        );
    }

    pub(super) fn clear_pane(&mut self, cx: &mut Context<Self>) {
        if let Some(method) = self
            .focused_pane()
            .as_deref()
            .and_then(requests::clear_pane)
        {
            self.request(method, Pending::Ignore);
            // Why: the rows a selection named are gone with the text.
            self.terminal
                .update(cx, |terminal, _| terminal.clear_selection());
        }
        cx.notify();
    }

    /// Asks for the link under the pointer, one question at a time. Why
    /// one: every pointer move would otherwise queue a request ahead of
    /// the person's own, and only the latest cell matters.
    pub(super) fn resolve_next_link(&mut self) {
        if !self.link().advertises("pane.link.resolve")
            || self
                .link()
                .pending
                .values()
                .any(|pending| matches!(pending, Pending::LinkResolve(_)))
        {
            return;
        }
        let Some(probe) = self.link_probe.take() else {
            return;
        };
        if let Some(method) = requests::resolve_link(
            &probe.pane_id,
            probe.column,
            probe.row,
            probe.content_revision,
            probe.offset_from_bottom,
        ) {
            self.request(method, Pending::LinkResolve(probe));
        }
    }

    pub(super) fn show_link(
        &mut self,
        probe: crate::terminal::LinkProbe,
        result: ResponseResult,
        cx: &mut Context<Self>,
    ) {
        if let ResponseResult::PaneLinkResolved { regions } = result {
            self.terminal
                .update(cx, |terminal, cx| terminal.show_link(&probe, regions, cx));
        }
        self.resolve_next_link();
    }

    pub(super) fn open_link(&mut self, pane_id: &str, col: u16, row: u16) {
        if let Some(method) = requests::activate_link(pane_id, col, row) {
            self.request(method, Pending::LinkActivate);
        }
    }
}
