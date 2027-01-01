use super::*;

fn restore_mode_bar(
    frame: &mut FrameData,
    bar: Option<Rect>,
    cells: Option<&[crate::protocol::CellData]>,
) {
    let (Some(bar), Some(cells)) = (bar, cells) else {
        return;
    };
    let start = usize::from(bar.y) * usize::from(frame.width) + usize::from(bar.x);
    frame.cells[start..start + usize::from(bar.width)].clone_from_slice(cells);
    if frame
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.y == bar.y)
    {
        frame.cursor = None;
    }
}

impl ClientShellState {
    fn compose_unavailable(&mut self, cols: u16, rows: u16) -> FrameData {
        let layout = self.layout(cols, rows);
        let mut buffer = Buffer::empty(Rect::new(0, 0, cols, rows));
        buffer.set_style(
            buffer.area,
            Style::default()
                .fg(self.config.palette.text)
                .bg(self.config.palette.panel_bg),
        );
        self.assumptions.hits.clear();
        self.check_marks.hits.clear();
        self.hits = ShellHitMap::default();
        let sidebar = if layout.sidebar.width > 0 {
            layout.sidebar
        } else {
            Rect::new(0, 1, cols, rows.saturating_sub(2))
        };
        let valid_navigation_target = self.mode == ClientShellMode::Navigate
            && self
                .navigate_workspace_id
                .as_ref()
                .is_some_and(|target| self.navigation_target_valid(target));
        let pending_workspace_highlight =
            self.pending_workspace_highlight.as_ref().filter(|pending| {
                self.mode != ClientShellMode::Navigate
                    && pending.target.endpoint_id == self.active_endpoint_id
                    && self.navigation_target_valid(&pending.target)
            });
        let cut = self.layout_cut(cols, rows);
        let has = |view| cut.as_deref().and_then(|cut| cut.builtin(view)).is_some();
        let whole_sidebar = cut.is_none() || has(crate::screen_layout::model::BuiltinView::Sidebar);
        // A resize invalidates pane geometry, not the healthy Local workspace chrome.
        let local_snapshot = self.snapshot.as_deref().filter(|_| {
            self.endpoints.len() == 1
                && !(self.sidebar_collapsed && whole_sidebar)
                && layout.sidebar.width > 0
                && self.endpoint_status(&self.active_endpoint_id)
                    == Some(ClientEndpointStatus::Online)
        });
        let files_in_sidebar = self.files_in_sidebar(&layout);
        // Why only for the machine shown and online: the retired cells are
        // that machine's, and an error or status message must stay readable.
        let paint_stale = self
            .stale_pane_frame
            .as_ref()
            .zip(self.snapshot.as_deref())
            .is_some_and(|(stale, snapshot)| {
                stale.tab_id == snapshot.focused_tab_id
                    && layout.mobile_header.is_empty()
                    && self.endpoint_error.is_none()
                    && self.endpoint_status(&self.active_endpoint_id)
                        == Some(ClientEndpointStatus::Online)
            });
        // Why the layout's parts stay with the retired cells: each step of a
        // boundary drag waits for resized terminals, and parts gone between
        // the steps flash.
        let parts = cut.clone().filter(|_| paint_stale);
        if let Some(cut) = parts.as_deref() {
            // Why reset: the layout's gaps show its own `bg` or the
            // terminal's, as in every other frame.
            let bg = self
                .screen_layout
                .as_ref()
                .and_then(|shown| shown.background())
                .unwrap_or(ratatui::style::Color::Reset);
            let area = buffer.area;
            buffer.set_style(area, Style::default().bg(bg));
            layout_parts::paint_frames(&mut buffer, cut, &self.config.palette);
        }
        // Why no stand-in sidebar under a hidden one: the retired cells
        // cover it, and its hit targets would take presses on them.
        let draw_sidebar = !(paint_stale && layout.sidebar.width == 0);
        let mut render_state = render::ShellRenderState {
            machine_diagnostics: &self.machine_diagnostics,
            endpoints: &self.endpoints,
            active_endpoint_id: &self.active_endpoint_id,
            collapsed_endpoints: &self.collapsed_endpoints,
            collapsed_groups: &self.collapsed_groups,
            remote_collapsed_groups: &self.remote_collapsed_groups,
            workspace_scroll: &mut self.workspace_scroll,
            agent_scroll: &mut self.agent_scroll,
            tab_scroll: &mut self.tab_scroll,
            reveal_focused_workspace: &mut self.reveal_focused_workspace,
            reveal_focused_tab: &mut self.reveal_focused_tab,
            sidebar_collapsed: false,
            sidebar_section_split: self.sidebar_section_split,
            tab_drag_insert_index: None,
            selected_workspace_id: self
                .navigate_workspace_id
                .as_ref()
                .filter(|_| valid_navigation_target)
                .or_else(|| pending_workspace_highlight.map(|pending| &pending.target)),
            reveal_navigation_workspace: &mut self.reveal_navigation_workspace,
            reveal_agent_space: &mut self.reveal_agent_space,
            files_layer: false,
            agents_elsewhere: parts.is_some()
                && (has(crate::screen_layout::model::BuiltinView::Agents) || !whole_sidebar),
            usage_elsewhere: parts.is_some()
                && has(crate::screen_layout::model::BuiltinView::Usage),
            tab_numbers: false,
            dragged_workspace_id: None,
            workspace_drop_indicator_row: None,
        };
        let files_layer_snapshot = self.snapshot.as_deref().filter(|_| files_in_sidebar);
        if draw_sidebar {
            let endpoints = &self.endpoints;
            let active_endpoint_id = &self.active_endpoint_id;
            let config = &self.config;
            let any_snapshot = self.snapshot.as_deref();
            render::draw_sidebar_edge_aware(
                &mut buffer,
                sidebar,
                layout.sidebar.width > 0 && layout.sidebar_divider_on_left(),
                &config.palette,
                &mut self.hits,
                |buffer, sidebar, hits| {
                    if let Some(snapshot) = files_layer_snapshot {
                        super::files_layer::render_files_layer_chrome(
                            buffer,
                            sidebar,
                            snapshot,
                            endpoints,
                            active_endpoint_id,
                            config,
                            hits,
                        );
                    } else if let Some(snapshot) = local_snapshot {
                        render::render_sidebar(
                            buffer,
                            sidebar,
                            snapshot,
                            config,
                            &mut render_state,
                            hits,
                        );
                    } else {
                        super::endpoint_sidebar::render_expanded(
                            buffer,
                            sidebar,
                            any_snapshot,
                            config,
                            &mut render_state,
                            hits,
                        );
                    }
                },
            );
        }
        let stale = self
            .stale_pane_frame
            .as_ref()
            .zip(self.snapshot.as_deref())
            .filter(|_| paint_stale);
        if let Some((stale, snapshot)) = stale {
            // Why before the message, mode bar and notice: they are drawn
            // over the terminals, and the retired cells must not cover them.
            paint_stale_frame(&mut buffer, &stale.frame, layout.pane_surface);
            let tab_options = layout_parts::tab_options(cut.as_deref());
            // Why not the tabs down a column: they are one of the layout's
            // parts below.
            if layout.tab_bar.height > 0 && tab_options.vertical != Some(true) {
                render::render_tab_bar(
                    &mut buffer,
                    layout.tab_bar,
                    snapshot,
                    &self.config,
                    &mut self.tab_scroll,
                    &mut self.reveal_focused_tab,
                    None,
                    tab_options.numbers,
                    &mut self.hits,
                );
            }
            if let Some(cut) = parts.as_deref() {
                layout_parts::render_parts(
                    &mut buffer,
                    cut,
                    layout_parts::PartsContext {
                        layout: &layout,
                        whole_sidebar,
                        files_layer: self.layout_files_layer(),
                        snapshot,
                        config: &self.config,
                    },
                    &mut self.agent_scroll,
                    &mut self.hits,
                );
                layout_parts::render_plugin_views(
                    &mut buffer,
                    cut,
                    layout_parts::ViewsContext {
                        cache: &self.layout_plugins.cache,
                        advertised: self
                            .endpoint_advertises(&self.active_endpoint_id, "plugin.view.read"),
                        clock_ms: self.layout_clock.elapsed().as_millis(),
                        palette: &self.config.palette,
                    },
                    &mut self.layout_view_uis,
                    &mut self.layout_view_hits,
                );
            }
        }
        // Why not under the full-screen files: they cover the parts, which
        // must take no press there.
        if self.investigation_full_screen() {
            self.layout_view_hits.clear();
        } else {
            self.layout_hits = parts;
        }
        if !self.config.mouse_capture {
            self.hits = ShellHitMap::default();
        }
        let message = self.endpoint_error.clone().unwrap_or_else(|| {
            let status = self
                .endpoint_status(&self.active_endpoint_id)
                .unwrap_or(ClientEndpointStatus::Connecting);
            let (_, label, _) = endpoint_status_presentation(status, &self.config.palette);
            format!(
                "{}: {label}. Select a connected machine.",
                self.active_endpoint_label()
            )
        });
        let message_area = if layout.sidebar.width > 0 {
            layout.pane_surface
        } else {
            Rect::new(0, 0, cols, 1)
        };
        if !paint_stale && (local_snapshot.is_none() || self.endpoint_error.is_some()) {
            render::put_text(
                &mut buffer,
                message_area.x,
                message_area.y,
                message_area.width,
                &message,
                Style::default().fg(self.config.palette.overlay0),
            );
        }
        render::render_mode_bar(
            &mut buffer,
            Rect::new(0, 0, cols, rows),
            self.mode,
            None,
            self.endpoint_error.as_deref(),
            false,
            &self.config.keybinds,
            &self.config.palette,
        );
        if let Some(notice) = &self.visible_endpoint_notice {
            self.hits.notification_toast = endpoint_notices::render_notice(
                &mut buffer,
                Rect::new(0, 0, cols, rows),
                notice,
                1,
                &self.config.palette,
            );
        }
        FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[])
    }

    pub(crate) fn compose(
        &mut self,
        cols: u16,
        rows: u16,
    ) -> Option<crate::client::frame_output::ComposedFrame> {
        let mut composed = self.compose_layers(cols, rows)?;
        self.refresh_divider_hover();
        self.paint_divider_highlight(&mut composed.frame);
        Some(composed)
    }

    fn compose_layers(
        &mut self,
        cols: u16,
        rows: u16,
    ) -> Option<crate::client::frame_output::ComposedFrame> {
        self.reserve_board_marks();
        self.last_composed_at = Some(std::time::Instant::now());
        self.selection_repaint_deadline = None;
        // Every path below either redraws the card or leaves it undrawn, so a
        // stale area must never cancel an upload.
        self.hits.upload_progress = Rect::default();
        // Why here rather than only in `render_investigation`: frames that
        // draw no workbench would leave the last rects routing input.
        self.investigation_hits = investigation::Hits::default();
        if self.last_composed_size != Some((cols, rows)) && self.mode == ClientShellMode::Navigate {
            self.reveal_navigation_workspace = true;
            self.reveal_mobile_workspace = true;
        }
        self.last_composed_size = Some((cols, rows));
        self.refresh_files_fallback(cols, rows);
        let valid_navigation_target = self.mode == ClientShellMode::Navigate
            && self
                .navigate_workspace_id
                .as_ref()
                .is_some_and(|target| self.navigation_target_valid(target));
        let pending_workspace_highlight =
            self.pending_workspace_highlight.as_ref().filter(|pending| {
                self.mode != ClientShellMode::Navigate
                    && pending.target.endpoint_id == self.active_endpoint_id
                    && self.navigation_target_valid(&pending.target)
            });
        let replaced = self.investigation_full_screen()
            || self.snapshot.is_none()
            || self.pane_surface.is_none();
        if replaced {
            // Why cleared here and not before a `None`: these frames draw no
            // layout, while a `None` keeps the last frame and its parts.
            self.layout_hits = None;
            self.layout_overlay_hits = None;
            self.layout_view_hits.clear();
        }
        if self.investigation_full_screen() {
            return self.compose_investigation_only(cols, rows);
        }
        if self.snapshot.is_none() || self.pane_surface.is_none() {
            // Why the workbench path: until the resized terminals arrive, a
            // docked files region would otherwise vanish for a frame.
            if self.layout(cols, rows).files_region.is_some() {
                return self.compose_investigation_only(cols, rows);
            }
            // Why closed: this frame draws no layout menu, and an open one
            // would take keys and presses unseen.
            self.layout_menu = None;
            return Some(self.compose_unavailable(cols, rows).into());
        }
        let snapshot = self.snapshot.as_deref()?;
        // Do not compose a retained surface while waiting for its matching snapshot or
        // connection generation.
        if self.pending_pane_surface.is_some()
            || self.pane_surface_generation != self.active_snapshot_generation
        {
            return None;
        }
        let surface = self.pane_surface.as_ref()?;
        if snapshot.revision != surface.projection_revision {
            return None;
        }
        let layout = self.layout(cols, rows);
        let cut = self.layout_cut(cols, rows);
        let files_layer = self.files_in_sidebar(&layout);
        if self.last_tab_bar_width != Some(layout.tab_bar.width) {
            self.last_tab_bar_width = Some(layout.tab_bar.width);
            self.reveal_focused_tab = true;
        }
        let tab_drag_insert_index = match &self.chrome_drag {
            Some(ClientChromeDrag::Tab { insert_index, .. }) => *insert_index,
            _ => None,
        };
        let (dragged_workspace_id, workspace_drop_indicator_row) = match &self.chrome_drag {
            Some(ClientChromeDrag::Workspace {
                source_workspace_id,
                target,
            }) => (
                Some(source_workspace_id.as_str()),
                target.as_ref().map(|(_, row)| *row),
            ),
            _ => (None, None),
        };
        let mut buffer = Buffer::empty(Rect::new(0, 0, cols, rows));
        if let Some(cut) = cut.as_deref() {
            // Why only a layout's own `bg`: the shell leaves the background
            // to the terminal unless a layout names one for its gaps.
            if let Some(bg) = self
                .screen_layout
                .as_ref()
                .and_then(|shown| shown.background())
            {
                let area = buffer.area;
                buffer.set_style(area, Style::default().bg(bg));
            }
            layout_parts::paint_frames(&mut buffer, cut, &self.config.palette);
        }
        use crate::screen_layout::model::BuiltinView;
        let has = |view: BuiltinView| cut.as_deref().and_then(|cut| cut.builtin(view));
        // Why only the whole sidebar folds: a layout's space list has no
        // folded form; the layout's own stacks fold instead.
        let whole_sidebar = cut.is_none() || has(BuiltinView::Sidebar).is_some();
        self.hits = render::render_shell(
            &mut buffer,
            layout,
            snapshot,
            &self.config,
            render::ShellRenderState {
                machine_diagnostics: &self.machine_diagnostics,
                endpoints: &self.endpoints,
                active_endpoint_id: &self.active_endpoint_id,
                collapsed_endpoints: &self.collapsed_endpoints,
                collapsed_groups: &self.collapsed_groups,
                remote_collapsed_groups: &self.remote_collapsed_groups,
                workspace_scroll: &mut self.workspace_scroll,
                agent_scroll: &mut self.agent_scroll,
                tab_scroll: &mut self.tab_scroll,
                reveal_focused_workspace: &mut self.reveal_focused_workspace,
                reveal_focused_tab: &mut self.reveal_focused_tab,
                sidebar_collapsed: self.sidebar_collapsed && whole_sidebar,
                sidebar_section_split: self.sidebar_section_split,
                tab_drag_insert_index,
                selected_workspace_id: self
                    .navigate_workspace_id
                    .as_ref()
                    .filter(|_| valid_navigation_target)
                    .or_else(|| pending_workspace_highlight.map(|pending| &pending.target)),
                reveal_navigation_workspace: &mut self.reveal_navigation_workspace,
                reveal_agent_space: &mut self.reveal_agent_space,
                files_layer,
                // Why a space list on its own lists no agents: the layout
                // places `builtin:agents` where it wants them, as herdr-gpui
                // reads it, and only the whole sidebar keeps them inside.
                agents_elsewhere: has(BuiltinView::Agents).is_some() || !whole_sidebar,
                usage_elsewhere: has(BuiltinView::Usage).is_some(),
                tab_numbers: layout_parts::tab_options(cut.as_deref()).numbers,
                dragged_workspace_id,
                workspace_drop_indicator_row,
            },
        );
        if let Some(cut) = cut.as_deref() {
            layout_parts::render_parts(
                &mut buffer,
                cut,
                layout_parts::PartsContext {
                    layout: &layout,
                    whole_sidebar,
                    files_layer: self.layout_files_layer(),
                    snapshot,
                    config: &self.config,
                },
                &mut self.agent_scroll,
                &mut self.hits,
            );
        }
        self.layout_view_hits.clear();
        if let Some(cut) = cut.as_deref() {
            let advertised = self.endpoint_advertises(&self.active_endpoint_id, "plugin.view.read");
            layout_parts::render_plugin_views(
                &mut buffer,
                cut,
                layout_parts::ViewsContext {
                    cache: &self.layout_plugins.cache,
                    advertised,
                    clock_ms: self.layout_clock.elapsed().as_millis(),
                    palette: &self.config.palette,
                },
                &mut self.layout_view_uis,
                &mut self.layout_view_hits,
            );
        }
        (self.assumptions.hits, self.check_marks.hits) = self.draw_agent_marks(&mut buffer, false);
        self.layout_hits = cut.clone();
        self.hits.panes = surface
            .panes
            .iter()
            .map(|pane| PaneHit {
                rect: Rect::new(
                    layout.pane_surface.x.saturating_add(pane.rect.x),
                    layout.pane_surface.y.saturating_add(pane.rect.y),
                    pane.rect.width,
                    pane.rect.height,
                ),
                inner_rect: Rect::new(
                    layout.pane_surface.x.saturating_add(pane.inner_rect.x),
                    layout.pane_surface.y.saturating_add(pane.inner_rect.y),
                    pane.inner_rect.width,
                    pane.inner_rect.height,
                ),
                scrollbar_rect: pane.scrollbar_rect.map(|rect| {
                    Rect::new(
                        layout.pane_surface.x.saturating_add(rect.x),
                        layout.pane_surface.y.saturating_add(rect.y),
                        rect.width,
                        rect.height,
                    )
                }),
                scroll: pane.scroll.map(|metrics| crate::pane::ScrollMetrics {
                    offset_from_bottom: usize::try_from(metrics.offset_from_bottom)
                        .unwrap_or(usize::MAX),
                    max_offset_from_bottom: usize::try_from(metrics.max_offset_from_bottom)
                        .unwrap_or(usize::MAX),
                    viewport_rows: usize::try_from(metrics.viewport_rows).unwrap_or(usize::MAX),
                }),
                pane_id: pane.pane_id.clone(),
                popup: false,
                mouse_reporting: pane.mouse_reporting,
                sgr_pixel_mouse: pane.sgr_pixel_mouse,
                pixel_width: pane.pixel_width,
                pixel_height: pane.pixel_height,
            })
            .collect();
        let topology_signature = pane_surface_topology_signature(surface);
        self.hits.pane_splits = surface
            .splits
            .iter()
            .map(|split| PaneSplitHit {
                direction: split.direction,
                pos: match split.direction {
                    crate::protocol::PaneSurfaceSplitDirection::Horizontal => {
                        layout.pane_surface.x.saturating_add(split.pos)
                    }
                    crate::protocol::PaneSurfaceSplitDirection::Vertical => {
                        layout.pane_surface.y.saturating_add(split.pos)
                    }
                },
                area: Rect::new(
                    layout.pane_surface.x.saturating_add(split.area.x),
                    layout.pane_surface.y.saturating_add(split.area.y),
                    split.area.width,
                    split.area.height,
                ),
                hit_rect: Rect::new(
                    layout.pane_surface.x.saturating_add(split.hit_rect.x),
                    layout.pane_surface.y.saturating_add(split.hit_rect.y),
                    split.hit_rect.width,
                    split.hit_rect.height,
                ),
                path: split.path.clone(),
                topology_signature,
            })
            .collect();
        if !self.config.mouse_capture {
            self.hits.pane_splits.clear();
        }
        let mode_bar_area = if let Some(status) = has(BuiltinView::Status) {
            status
        } else if layout.mobile_header.is_empty()
            && self.config.tab_bar_position == TabBarPositionConfig::Bottom
            && !layout.tab_bar.is_empty()
        {
            layout.tab_bar
        } else {
            layout.pane_surface
        };
        let mobile_navigate_panel = !layout.mobile_header.is_empty()
            && self.mode == ClientShellMode::Navigate
            && self.endpoint_error.is_none();
        let mode_bar = if mobile_navigate_panel || self.overlay.is_some() {
            None
        } else {
            render::render_mode_bar(
                &mut buffer,
                mode_bar_area,
                self.mode,
                self.copy_mode.as_ref(),
                self.endpoint_error.as_deref(),
                snapshot.update_available.is_some(),
                &self.config.keybinds,
                &self.config.palette,
            )
        };
        if mode_bar == Some(layout.tab_bar) {
            self.hits.tabs.clear();
            self.hits.new_tab = Rect::default();
            self.hits.tab_scroll_left = Rect::default();
            self.hits.tab_scroll_right = Rect::default();
        }
        let mut frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[]);
        let mode_bar_cells = mode_bar.map(|bar| {
            let start = usize::from(bar.y) * usize::from(frame.width) + usize::from(bar.x);
            frame.cells[start..start + usize::from(bar.width)].to_vec()
        });
        blit_pane_surface(&mut frame, &surface.frame, layout.pane_surface);
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        let mut occlusion = crate::kitty_graphics::surface::Occlusion::default();
        let has_selection = self
            .selection
            .as_ref()
            .is_some_and(|selection| selection.is_visible());
        let has_search = self
            .copy_mode
            .as_ref()
            .is_some_and(|copy_mode| !copy_mode.search_matches.is_empty());
        if has_selection || has_search {
            let cursor = frame.cursor.clone();
            let mut composed = frame.to_ratatui_buffer()?;
            for hit in &self.hits.panes {
                let copy_surface_coherent =
                    client_copy_surface_coherent(self.copy_mode.as_ref(), hit);
                if copy_surface_coherent {
                    render_client_copy_search_highlights(
                        &mut composed,
                        self.copy_mode.as_ref(),
                        hit,
                        &self.config.palette,
                        false,
                        &mut occlusion,
                    );
                }
                let selection_is_stale_copy_projection = !copy_surface_coherent
                    && self.copy_mode.as_ref().is_some_and(|copy_mode| {
                        copy_mode.pane_id == hit.pane_id
                            && self
                                .selection
                                .as_ref()
                                .is_some_and(|selection| selection.pane_id == hit.pane_id)
                    });
                if !selection_is_stale_copy_projection {
                    if let Some(selection) =
                        self.selection.as_ref().filter(|s| s.pane_id == hit.pane_id)
                    {
                        for rect in selection.visible_rects(hit.inner_rect, hit.scroll) {
                            occlusion.cover(rect);
                        }
                    }
                    crate::ui::render_selection_highlight(
                        self.selection.as_ref(),
                        &mut composed,
                        &hit.pane_id,
                        hit.inner_rect,
                        hit.scroll,
                        &self.config.palette,
                        crate::terminal_theme::TerminalTheme {
                            background: self.host_theme.background,
                            ..Default::default()
                        },
                    );
                }
                if copy_surface_coherent {
                    render_client_copy_search_highlights(
                        &mut composed,
                        self.copy_mode.as_ref(),
                        hit,
                        &self.config.palette,
                        true,
                        &mut occlusion,
                    );
                }
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        self.render_link_hover(&mut frame, &mut occlusion);
        if self.mode == ClientShellMode::Copy {
            frame.cursor = None;
            if let Some(copy_mode) = self.copy_mode.as_ref() {
                if let Some(hit) = self.hits.panes.iter().find(|hit| {
                    hit.pane_id == copy_mode.pane_id
                        && client_copy_surface_coherent(Some(copy_mode), hit)
                }) {
                    let viewport_top = copy_mode
                        .max_offset_from_bottom
                        .saturating_sub(copy_mode.offset_from_bottom)
                        .min(u32::MAX as usize) as u32;
                    let viewport_row = copy_mode.cursor.row.saturating_sub(viewport_top);
                    let x = hit.inner_rect.x.saturating_add(copy_mode.cursor.col);
                    let y = hit.inner_rect.y.saturating_add(viewport_row as u16);
                    if viewport_row < u32::from(hit.inner_rect.height)
                        && copy_mode.cursor.col < hit.inner_rect.width
                        && x < frame.width
                        && y < frame.height
                    {
                        let mut composed = frame.to_ratatui_buffer()?;
                        occlusion.cover(Rect::new(x, y, 1, 1));
                        composed[(x, y)].set_style(
                            Style::default()
                                .fg(match self.config.palette.panel_bg {
                                    ratatui::style::Color::Reset => self.config.palette.surface_dim,
                                    color => color,
                                })
                                .bg(self.config.palette.accent)
                                .add_modifier(Modifier::BOLD),
                        );
                        frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
                    } else {
                        frame.cursor = None;
                    }
                }
            }
        }
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        self.hits.notification_toast = Rect::default();
        let has_config_diagnostic = self.config_diagnostic.is_some();
        let active_lifecycle = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id)
            .filter(|endpoint| endpoint.status != ClientEndpointStatus::Online)
            .map(|endpoint| (endpoint.label.clone(), endpoint.status));
        if has_config_diagnostic
            || active_lifecycle.is_some()
            || self.visible_endpoint_notice.is_some()
            || self.visible_notification.is_some()
            || self.upload_progress.is_some()
        {
            let cursor = frame.cursor.clone();
            let mut composed = frame.to_ratatui_buffer()?;
            if let Some(diagnostic) = self.config_diagnostic.as_deref() {
                let diagnostic_area = if layout.mobile_header.is_empty() {
                    Rect::new(0, 0, cols, rows)
                } else {
                    layout.pane_surface
                };
                crate::ui::render_config_diagnostic_buffer(
                    &mut composed,
                    diagnostic_area,
                    diagnostic,
                    &self.config.palette,
                    |rect| occlusion.cover(rect),
                );
            }
            let lifecycle_offset = active_lifecycle.as_ref().map_or(0, |(label, status)| {
                occlusion.cover(endpoint_notices::render_lifecycle_banner(
                    &mut composed,
                    Rect::new(0, 0, cols, rows),
                    label,
                    *status,
                    u16::from(has_config_diagnostic) + layout.mobile_header.height,
                    &self.config.palette,
                ));
                1
            });
            if let Some(notice) = self.visible_endpoint_notice.as_ref() {
                self.hits.notification_toast = if layout.mobile_header.is_empty() {
                    endpoint_notices::render_notice(
                        &mut composed,
                        Rect::new(0, 0, cols, rows),
                        notice,
                        u16::from(has_config_diagnostic) + lifecycle_offset,
                        &self.config.palette,
                    )
                } else {
                    endpoint_notices::render_mobile_banner(
                        &mut composed,
                        Rect::new(0, 0, cols, rows),
                        notice,
                        has_config_diagnostic || lifecycle_offset > 0,
                        &self.config.palette,
                    )
                };
            } else if let Some(notification) = self.visible_notification.as_ref() {
                self.hits.notification_toast = if layout.mobile_header.is_empty() {
                    notifications::render_visible_notification(
                        &mut composed,
                        Rect::new(0, 0, cols, rows),
                        notification,
                        self.config.toast_position,
                        u16::from(has_config_diagnostic) + lifecycle_offset,
                        &self.config.palette,
                    )
                } else {
                    notifications::render_mobile_notification_banner(
                        &mut composed,
                        Rect::new(0, 0, cols, rows),
                        notification,
                        has_config_diagnostic || lifecycle_offset > 0,
                        &self.config.palette,
                    )
                };
            }
            occlusion.cover(self.hits.notification_toast);
            if let Some(progress) = self.upload_progress.as_ref() {
                // Below any notice, so a failure toast never hides the card.
                let below_notice = self.hits.notification_toast.height;
                self.hits.upload_progress = notifications::render_notification_card(
                    &mut composed,
                    Rect::new(0, 0, cols, rows),
                    &progress.title,
                    &progress.body,
                    crate::config::ToastHerdrPosition::TopRight,
                    u16::from(has_config_diagnostic)
                        + lifecycle_offset
                        + layout.mobile_header.height
                        + below_notice,
                    if progress.cancellable {
                        self.config.palette.accent
                    } else {
                        self.config.palette.yellow
                    },
                    &self.config.palette,
                );
                occlusion.cover(self.hits.upload_progress);
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        if let Some(feedback) = self.copy_feedback.as_ref() {
            let cursor = frame.cursor.clone();
            let mut composed = frame.to_ratatui_buffer()?;
            let base_offset = u16::from(has_config_diagnostic);
            let feedback_area = if layout.mobile_header.is_empty() {
                layout.pane_surface
            } else {
                Rect::new(0, 0, cols, rows)
            };
            let offset = crate::ui::copy_feedback_offset_for_toast(
                feedback_area,
                feedback,
                base_offset,
                self.config.clipboard_toast_position,
                self.hits.notification_toast,
            );
            occlusion.cover(crate::ui::render_copy_feedback_buffer(
                &mut composed,
                feedback_area,
                feedback,
                offset,
                self.config.clipboard_toast_position,
                &self.config.palette,
            ));
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        self.hits.popup = None;
        if let Some(popup) = surface.popup.as_deref() {
            let width = popup.width.map(client_popup_size);
            let height = popup.height.map(client_popup_size);
            if let Some(geometry) =
                crate::popup_size::resolve_popup_geometry(width, height, layout.pane_surface)
            {
                occlusion.start_popup(geometry.outer);
                let mut composed = frame.to_ratatui_buffer()?;
                let block = ratatui::widgets::Block::default()
                    .borders(ratatui::widgets::Borders::ALL)
                    .border_style(ratatui::style::Style::default().fg(self.config.palette.accent))
                    .title(popup.title.clone())
                    .style(ratatui::style::Style::default().bg(self.config.palette.panel_bg));
                ratatui::widgets::Widget::render(
                    ratatui::widgets::Clear,
                    geometry.outer,
                    &mut composed,
                );
                ratatui::widgets::Widget::render(block, geometry.outer, &mut composed);
                frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
                blit_pane_surface(&mut frame, &popup.frame, geometry.inner);
                self.hits.popup = Some(PaneHit {
                    rect: geometry.outer,
                    inner_rect: geometry.inner,
                    scrollbar_rect: None,
                    scroll: None,
                    pane_id: popup.terminal_id.clone(),
                    popup: true,
                    mouse_reporting: popup.mouse_reporting,
                    sgr_pixel_mouse: popup.sgr_pixel_mouse,
                    pixel_width: popup.pixel_width,
                    pixel_height: popup.pixel_height,
                });
            }
        }
        if !layout.mobile_header.is_empty()
            && self.mode == ClientShellMode::Navigate
            && self.overlay.is_none()
        {
            let mut composed = frame.to_ratatui_buffer()?;
            occlusion.cover(composed.area);
            super::mobile::render_mobile_switcher(
                &mut composed,
                Rect::new(0, 0, cols, rows),
                snapshot,
                &self.endpoints,
                &self.active_endpoint_id,
                &self.config,
                self.navigate_workspace_id
                    .as_ref()
                    .filter(|_| valid_navigation_target),
                &mut self.mobile_switcher_scroll,
                &mut self.reveal_mobile_workspace,
                &mut self.hits,
            );
            if let Some((label, status)) = active_lifecycle.as_ref() {
                let _ = endpoint_notices::render_lifecycle_banner(
                    &mut composed,
                    Rect::new(0, 0, cols, rows),
                    label,
                    *status,
                    2,
                    &self.config.palette,
                );
            }
            if let Some(notice) = self.visible_endpoint_notice.as_ref() {
                self.hits.notification_toast = endpoint_notices::render_mobile_banner(
                    &mut composed,
                    Rect::new(0, 0, cols, rows),
                    notice,
                    active_lifecycle.is_some(),
                    &self.config.palette,
                );
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
            self.hits.panes.clear();
            self.hits.pane_splits.clear();
            self.hits.popup = None;
        }
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        if let Some(bar) = mode_bar {
            occlusion.cover(bar);
        }
        if self.workbench.tabs.iter().any(|t| {
            t.endpoint == self.active_endpoint_id
                && t.browser.workspace_id
                    == self
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.focused_workspace_id.clone())
        }) {
            if let Some(region) = layout.files_region {
                let mut composed = frame.to_ratatui_buffer()?;
                // Why not after the files: a files menu is clamped to the
                // screen, not the region, and may cross the divider column.
                render_files_divider(
                    &mut composed,
                    layout.files_divider,
                    self.workbench.placement.dock,
                    &self.config.palette,
                );
                let files_cursor = self.render_investigation(&mut composed, layout);
                if self.config.mouse_capture {
                    self.hits.files_divider = layout.files_divider;
                }
                let menu = self.investigation_hits.menu_area;
                for rect in [region, layout.files_divider, menu] {
                    occlusion.cover(rect);
                }
                let cursor = if self.files_has_focus() {
                    self.investigation_hits.focused_cursor = files_cursor.clone();
                    files_cursor
                } else {
                    frame.cursor.clone()
                };
                frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
                frame.clear_hyperlinks_in(region);
                frame.clear_hyperlinks_in(menu);
                self.reconcile_menu_scroll();
                self.reconcile_tree_scroll();
            } else {
                // Only chrome changes while reading terminal output. Avoid a
                // full-frame round trip for an inactive investigation tab.
                self.render_investigation(&mut buffer, layout);
                for y in layout.tab_bar.y..layout.tab_bar.bottom() {
                    for x in layout.tab_bar.x..layout.tab_bar.right() {
                        if let Some(cell) = buffer.cell((x, y)) {
                            frame.cells
                                [usize::from(y) * usize::from(frame.width) + usize::from(x)] =
                                crate::protocol::CellData::from_ratatui_cell(cell);
                        }
                    }
                }
            }
            restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        }

        self.compose_layout_overlay(&mut frame, &mut occlusion);
        self.compose_shell_overlays(&mut frame, &mut occlusion)?;
        if self.endpoint_status(&self.active_endpoint_id) != Some(ClientEndpointStatus::Online) {
            frame.cursor = None;
            self.hits.panes.clear();
            self.hits.pane_splits.clear();
            self.hits.popup = None;
        }
        let graphics = self.compose_graphics(layout, &occlusion);
        Some(crate::client::frame_output::ComposedFrame { frame, graphics })
    }
}

impl ClientShellState {
    /// Draws the open layout overlay and a plugin item's menu over the
    /// frame, under the shell's own overlays.
    fn compose_layout_overlay(
        &mut self,
        frame: &mut FrameData,
        occlusion: &mut crate::kitty_graphics::surface::Occlusion,
    ) {
        let area = Rect::new(0, 0, frame.width, frame.height);
        self.keep_layout_edit_on_shown();
        if frame.width <= self.config.mobile_width_threshold {
            // Why closed: the compact arrangement draws no layout, so its
            // overlay would cover the compact screen and take its input,
            // and an edit would take input with nothing drawn.
            self.layout_overlay = None;
            self.layout_edit = None;
        }
        let cut = match (self.screen_layout.as_ref(), self.layout_overlay.as_deref()) {
            (Some(shown), Some(id)) => shown.cut_overlay(id, area, Default::default()),
            _ => None,
        };
        self.layout_overlay_hits = cut.map(std::sync::Arc::new);
        if self.layout_overlay_hits.is_none()
            && self.layout_menu.is_none()
            && self.layout_edit.is_none()
        {
            return;
        }
        let Some(mut composed) = frame.to_ratatui_buffer() else {
            return;
        };
        let cursor = frame.cursor.clone();
        if let Some(cut) = self.layout_overlay_hits.clone() {
            if let Some(panel) = cut.frames.first().map(|panel| panel.rect) {
                ratatui::widgets::Widget::render(ratatui::widgets::Clear, panel, &mut composed);
                composed.set_style(panel, Style::default().bg(self.config.palette.panel_bg));
                occlusion.cover(panel);
            }
            layout_parts::paint_frames(&mut composed, &cut, &self.config.palette);
            // Why the views' presses go first: the overlay covers the
            // window's views under it.
            self.layout_view_hits.clear();
            layout_parts::render_plugin_views(
                &mut composed,
                &cut,
                layout_parts::ViewsContext {
                    cache: &self.layout_plugins.cache,
                    advertised: self
                        .endpoint_advertises(&self.active_endpoint_id, "plugin.view.read"),
                    clock_ms: self.layout_clock.elapsed().as_millis(),
                    palette: &self.config.palette,
                },
                &mut self.layout_view_uis,
                &mut self.layout_view_hits,
            );
            (self.assumptions.hits, self.check_marks.hits) =
                self.draw_agent_marks(&mut composed, true);
            layout_parts::render_strips(&mut composed, &cut, &self.config.palette);
            layout_parts::render_dividers(&mut composed, &cut, &self.config.palette);
        }
        if let Some(cut) = self
            .layout_hits
            .clone()
            .filter(|_| self.layout_edit.is_some())
        {
            self.render_layout_edit(&mut composed, &cut);
        }
        if let Some(menu) = self.layout_menu.as_mut() {
            let items = menu.items();
            if let Some(rendered) = render::menu_widget::render_menu(
                &mut composed,
                &items,
                render::menu_widget::MenuAnchor::TopLeft {
                    x: menu.x,
                    y: menu.y,
                },
                render::menu_widget::MenuLook::default(),
                menu.highlighted,
                menu.scroll,
                &self.config.palette,
            ) {
                occlusion.cover(rendered.area);
                menu.rows = rendered.rows;
                menu.scroll = rendered.scroll;
            }
        }
        frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
    }

    fn compose_shell_overlays(
        &mut self,
        frame: &mut FrameData,
        occlusion: &mut crate::kitty_graphics::surface::Occlusion,
    ) -> Option<()> {
        let mut menu_scroll = None;
        if let Some(overlay) = self.overlay.as_ref() {
            let snapshot = self.snapshot.as_deref()?;
            let mut composed = frame.to_ratatui_buffer()?;
            let overlay_area;
            let cursor = if let ClientShellOverlay::ContextMenu(menu) = overlay {
                let rendered =
                    render::render_context_menu(&mut composed, menu, &self.config.palette)?;
                occlusion.cover(rendered.area);
                overlay_area = rendered.area;
                self.hits.context_menu_rows = rendered.menu_rows;
                menu_scroll = Some(rendered.menu_scroll);
                None
            } else if let ClientShellOverlay::GlobalMenu(menu) = overlay {
                let rendered = render::render_global_menu(
                    &mut composed,
                    self.hits.global_launcher,
                    menu,
                    snapshot,
                    &self.config.palette,
                )?;
                occlusion.cover(rendered.area);
                overlay_area = rendered.area;
                self.hits.global_menu_rows = rendered.menu_rows;
                menu_scroll = Some(rendered.menu_scroll);
                None
            } else if let ClientShellOverlay::NewWorkspaceMenu(menu) = overlay {
                let rendered = render::render_new_workspace_menu(
                    &mut composed,
                    self.hits.new_workspace,
                    menu,
                    &self.new_workspace_menu_items(),
                    &self.config.palette,
                )?;
                occlusion.cover(rendered.area);
                overlay_area = rendered.area;
                self.hits.new_workspace_menu_rows = rendered.menu_rows;
                menu_scroll = Some(rendered.menu_scroll);
                None
            } else {
                let rendered = render::render_client_overlay(
                    &mut composed,
                    overlay,
                    snapshot,
                    &self.endpoints,
                    &self.active_endpoint_id,
                    &self.config.keybinds,
                    &self.memo,
                    &self.config.palette,
                )?;
                occlusion.cover(rendered.area);
                overlay_area = rendered.area;
                self.hits.overlay_primary = rendered.primary;
                self.hits.overlay_clear = rendered.clear;
                self.hits.overlay_cancel = rendered.cancel;
                self.hits.navigator_popup = rendered.navigator_popup;
                self.hits.navigator_search = rendered.navigator_search;
                self.hits.navigator_rows = rendered.navigator_rows;
                self.hits.navigator_scrollbar = rendered.navigator_scrollbar;
                self.hits.navigator_scroll_metrics = rendered.navigator_scroll_metrics;
                self.hits.navigator_open_result = rendered.navigator_open_result;
                self.hits.goto_result_max_scroll = rendered.goto_result_max_scroll;
                self.hits.goto_result_viewport = rendered.goto_result_viewport;
                self.hits.goto_result_back = rendered.goto_result_back;
                self.hits.worktree_search = rendered.worktree_search;
                self.hits.worktree_rows = rendered.worktree_rows;
                self.hits.file_viewer_popup = rendered.file_viewer_popup;
                self.hits.file_viewer_filter = rendered.file_viewer_filter;
                self.hits.file_viewer_rows = rendered.file_viewer_rows;
                self.hits.file_viewer_buttons = rendered.file_viewer_buttons;
                self.hits.file_viewer_scroll = rendered.file_viewer_scroll;
                self.hits.memo_popup = rendered.memo_popup;
                self.hits.memo_body = rendered.memo_body;
                self.hits.memo_buttons = rendered.memo_buttons;
                self.hits.memo_scroll = rendered.memo_scroll;
                self.hits.assumptions_buttons = rendered.assumptions_buttons;
                self.hits.assumptions_max_scroll = rendered.assumptions_max_scroll;
                self.hits.verify_buttons = rendered.verify_buttons;
                self.hits.verify_scroll = rendered.verify_scroll;
                self.hits.check_results_buttons = rendered.check_results_buttons;
                self.hits.check_results_max_scroll = rendered.check_results_max_scroll;
                self.hits.agent_sessions_buttons = rendered.agent_sessions_buttons;
                self.hits.overlay_favorite = rendered.favorite;
                self.hits.overlay_secondary = rendered.secondary;
                self.hits.open_picker_favorites = rendered.favorite_marks;
                self.hits.help_popup = rendered.help_popup;
                self.hits.help_filter = rendered.help_filter;
                self.hits.help_scrollbar = rendered.help_scrollbar;
                self.hits.help_scroll_metrics = rendered.help_scroll_metrics;
                self.hits.help_max_scroll = rendered.help_max_scroll;
                self.hits.settings_popup = rendered.settings_popup;
                self.hits.settings_tabs = rendered.settings_tabs;
                self.hits.settings_choices = rendered.settings_choices;
                self.hits.product_announcement_scrollbar = rendered.product_announcement_scrollbar;
                self.hits.product_announcement_scroll_metrics =
                    rendered.product_announcement_scroll_metrics;
                self.hits.product_announcement_max_scroll =
                    rendered.product_announcement_max_scroll;
                self.hits.release_notes_scrollbar = rendered.release_notes_scrollbar;
                self.hits.release_notes_scroll_metrics = rendered.release_notes_scroll_metrics;
                self.hits.release_notes_max_scroll = rendered.release_notes_max_scroll;
                rendered.cursor
            };
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
            // Not left to the (position, symbol) re-attachment: a linked blank
            // behind the modal would match the modal's own blank cells.
            frame.clear_hyperlinks_in(overlay_area);
        }
        if let Some(scroll) = menu_scroll {
            match self.overlay.as_mut() {
                Some(ClientShellOverlay::ContextMenu(menu)) => menu.scroll = scroll,
                Some(ClientShellOverlay::GlobalMenu(menu)) => menu.scroll = scroll,
                Some(ClientShellOverlay::NewWorkspaceMenu(menu)) => menu.scroll = scroll,
                _ => {}
            }
        }
        if let Some(ClientShellOverlay::Help(help)) = self.overlay.as_mut() {
            help.scroll = help.scroll.min(self.hits.help_max_scroll);
        }
        if let Some(ClientShellOverlay::FileViewer(viewer)) = self.overlay.as_mut() {
            viewer.scroll = self.hits.file_viewer_scroll;
        }
        if matches!(self.overlay, Some(ClientShellOverlay::Memo(_))) {
            self.memo.keep_scroll(self.hits.memo_scroll);
            self.memo.keep_rows(self.hits.memo_body.width);
        }
        if let Some(ClientShellOverlay::ProductAnnouncement(announcement)) = self.overlay.as_mut() {
            announcement.scroll = announcement
                .scroll
                .min(u16::try_from(self.hits.product_announcement_max_scroll).unwrap_or(u16::MAX));
        }
        if let Some(ClientShellOverlay::ReleaseNotes(notes)) = self.overlay.as_mut() {
            notes.scroll = notes
                .scroll
                .min(u16::try_from(self.hits.release_notes_max_scroll).unwrap_or(u16::MAX));
        }
        Some(())
    }
    fn compose_investigation_only(
        &mut self,
        cols: u16,
        rows: u16,
    ) -> Option<crate::client::frame_output::ComposedFrame> {
        let layout = self.layout(cols, rows);
        let frame = self.compose_unavailable(cols, rows);
        let mut buffer = frame.to_ratatui_buffer()?;
        // Why only with a sidebar: without one the files cover the rows.
        if layout.sidebar.width > 0 {
            (self.assumptions.hits, self.check_marks.hits) =
                self.draw_agent_marks(&mut buffer, false);
        }
        if layout.files_region.is_some() {
            // Why not after the files: a files menu is clamped to the
            // screen, not the region, and may cross the divider column.
            render_files_divider(
                &mut buffer,
                layout.files_divider,
                self.workbench.placement.dock,
                &self.config.palette,
            );
            if self.config.mouse_capture {
                self.hits.files_divider = layout.files_divider;
            }
        }
        let files_cursor = self.render_investigation(&mut buffer, layout);
        let cursor = if layout.files_region.is_none() || self.files_has_focus() {
            files_cursor
        } else {
            None
        };
        self.reconcile_menu_scroll();
        self.reconcile_tree_scroll();
        if let Some(progress) = self.upload_progress.as_ref() {
            // Toasts are not drawn over the workbench, yet a tree upload must
            // stay cancellable from its card (spec Q5).
            self.hits.upload_progress = notifications::render_notification_card(
                &mut buffer,
                Rect::new(0, 0, cols, rows),
                &progress.title,
                &progress.body,
                crate::config::ToastHerdrPosition::TopRight,
                layout.mobile_header.height,
                if progress.cancellable {
                    self.config.palette.accent
                } else {
                    self.config.palette.yellow
                },
                &self.config.palette,
            );
        }
        let mut frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, cursor, &[]);
        let mut occlusion = crate::kitty_graphics::surface::Occlusion::default();
        occlusion.cover(layout.pane_surface);
        if let Some(region) = layout.files_region {
            occlusion.cover(region);
            occlusion.cover(layout.files_divider);
        }
        self.compose_layout_overlay(&mut frame, &mut occlusion);
        self.compose_shell_overlays(&mut frame, &mut occlusion)?;
        let graphics = self.compose_graphics(layout, &occlusion);
        Some(crate::client::frame_output::ComposedFrame { frame, graphics })
    }
}

/// Clears `area` to the terminal's own background and copies the retired
/// surface's cells to its top left, cut to it. Links are dropped: the
/// buffer carries none.
fn paint_stale_frame(buffer: &mut Buffer, stale: &FrameData, area: Rect) {
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.reset();
            }
        }
    }
    let Some(cells) = stale.to_ratatui_buffer() else {
        return;
    };
    let width = area.width.min(stale.width);
    let height = area.height.min(stale.height);
    for row in 0..height {
        for column in 0..width {
            if let (Some(cell), Some(target)) = (
                cells.cell((column, row)),
                buffer.cell_mut((area.x + column, area.y + row)),
            ) {
                *target = cell.clone();
            }
        }
    }
}

/// The line between the docked files region and the terminals, drawn like
/// the sidebar's edge.
fn render_files_divider(
    buffer: &mut Buffer,
    divider: Rect,
    dock: investigation::FilesDock,
    palette: &Palette,
) {
    let symbol = if dock == investigation::FilesDock::Bottom {
        "─"
    } else {
        "│"
    };
    let style = Style::default()
        .fg(palette.divider_line())
        .bg(palette.panel_bg);
    for y in divider.y..divider.bottom() {
        for x in divider.x..divider.right() {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_symbol(symbol);
                cell.set_style(style);
            }
        }
    }
}

fn client_copy_surface_coherent(copy_mode: Option<&ClientCopyModeState>, hit: &PaneHit) -> bool {
    copy_mode
        .filter(|copy_mode| copy_mode.pane_id == hit.pane_id)
        .is_none_or(|copy_mode| {
            copy_mode.geometry == (hit.inner_rect.width, hit.inner_rect.height)
                && hit.scroll.is_some_and(|scroll| {
                    scroll.offset_from_bottom == copy_mode.offset_from_bottom
                        && scroll.max_offset_from_bottom == copy_mode.max_offset_from_bottom
                })
        })
}

fn render_client_copy_search_highlights(
    buffer: &mut Buffer,
    copy_mode: Option<&ClientCopyModeState>,
    hit: &PaneHit,
    palette: &Palette,
    current_only: bool,
    occlusion: &mut crate::kitty_graphics::surface::Occlusion,
) {
    let Some(copy_mode) = copy_mode.filter(|copy_mode| copy_mode.pane_id == hit.pane_id) else {
        return;
    };
    if hit.inner_rect.is_empty() {
        return;
    }
    let top = copy_mode
        .max_offset_from_bottom
        .saturating_sub(copy_mode.offset_from_bottom)
        .min(u32::MAX as usize) as u32;
    let bottom = top.saturating_add(u32::from(hit.inner_rect.height.saturating_sub(1)));
    let style = if current_only {
        Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.text).bg(palette.surface1)
    };
    for (index, text_match) in copy_mode.search_matches.iter().enumerate() {
        if (copy_mode.search_current == Some(index)) != current_only
            || text_match.end.row < top
            || text_match.start.row > bottom
        {
            continue;
        }
        let start_row = text_match.start.row.max(top);
        let end_row = text_match.end.row.min(bottom);
        for absolute_row in start_row..=end_row {
            let viewport_row = absolute_row.saturating_sub(top) as u16;
            let start_col = if absolute_row == text_match.start.row {
                text_match.start.col
            } else {
                0
            };
            let end_col = if absolute_row == text_match.end.row {
                text_match.end.col
            } else {
                hit.inner_rect.width.saturating_sub(1)
            };
            let end_col = end_col.min(hit.inner_rect.width.saturating_sub(1));
            occlusion.cover(Rect::new(
                hit.inner_rect.x.saturating_add(start_col),
                hit.inner_rect.y.saturating_add(viewport_row),
                end_col.saturating_add(1).saturating_sub(start_col),
                1,
            ));
            for col in start_col..=end_col {
                buffer[(
                    hit.inner_rect.x.saturating_add(col),
                    hit.inner_rect.y.saturating_add(viewport_row),
                )]
                    .set_style(style);
            }
        }
    }
}

fn client_popup_size(size: crate::protocol::ClientShellPopupSize) -> crate::popup_size::PopupSize {
    match size {
        crate::protocol::ClientShellPopupSize::Cells(cells) => {
            crate::popup_size::PopupSize::Cells(cells)
        }
        crate::protocol::ClientShellPopupSize::Percent(percent) => {
            crate::popup_size::PopupSize::Percent(percent)
        }
    }
}
