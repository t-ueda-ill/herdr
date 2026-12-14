use super::render::{display_width, put_right_text, put_text, ShellRenderState};
use super::*;

fn collapsed_groups_for_endpoint<'a>(
    state: &'a ShellRenderState<'_>,
    endpoint_id: &ClientEndpointId,
) -> Option<&'a HashSet<String>> {
    if endpoint_id.is_local() {
        Some(state.collapsed_groups)
    } else {
        state.remote_collapsed_groups.get(endpoint_id)
    }
}

pub(super) fn render_collapsed(
    buffer: &mut Buffer,
    area: Rect,
    config: &ClientShellConfig,
    state: &mut ShellRenderState<'_>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    super::render::render_sidebar_background(buffer, area, palette);
    let (workspace_area, divider_y, detail_area) = super::sidebar::collapsed_sidebar_sections(area);
    let mut total_rows = 0usize;
    let mut selected_row = None;
    let reveal = std::mem::take(state.reveal_navigation_workspace);
    for endpoint in state.endpoints {
        total_rows += 1;
        if state.collapsed_endpoints.contains(&endpoint.endpoint_id) {
            continue;
        }
        if let Some(snapshot) = endpoint.snapshot.as_deref() {
            if reveal {
                if let Some(target) = state
                    .selected_workspace_id
                    .filter(|target| target.endpoint_id == endpoint.endpoint_id)
                {
                    selected_row = snapshot
                        .workspaces
                        .iter()
                        .position(|workspace| workspace.workspace_id == target.workspace_id)
                        .map(|index| total_rows + index);
                }
            }
            total_rows += snapshot.workspaces.len();
        }
    }
    let height = usize::from(workspace_area.height);
    let max_scroll = total_rows.saturating_sub(height);
    *state.workspace_scroll = (*state.workspace_scroll).min(max_scroll);
    if let Some(row) = selected_row {
        if row < *state.workspace_scroll {
            *state.workspace_scroll = row;
        } else if row >= state.workspace_scroll.saturating_add(height) {
            *state.workspace_scroll = row.saturating_add(1).saturating_sub(height).min(max_scroll);
        }
    }
    hits.workspace_max_scroll = max_scroll;
    let mut skip = *state.workspace_scroll;
    let mut y = workspace_area.y;
    for (index, endpoint) in state.endpoints.iter().enumerate() {
        if y >= workspace_area.bottom() {
            break;
        }
        let rect = Rect::new(workspace_area.x, y, workspace_area.width, 1);
        let active = &endpoint.endpoint_id == state.active_endpoint_id;
        let collapsed = state.collapsed_endpoints.contains(&endpoint.endpoint_id);
        if skip > 0 {
            skip -= 1;
        } else {
            if active && collapsed {
                buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
            }
            let label = if endpoint.endpoint_id.is_local() {
                "L".to_owned()
            } else {
                (index + 1).to_string()
            };
            let marker = if collapsed { "▸" } else { "▾" };
            put_text(
                buffer,
                rect.x,
                rect.y,
                rect.width.saturating_sub(1),
                &format!("{marker}{label}"),
                Style::default().fg(if endpoint.status == ClientEndpointStatus::Online {
                    palette.text
                } else {
                    palette.overlay0
                }),
            );
            let mut status_badge = Rect::default();
            if !endpoint.endpoint_id.is_local() {
                let (glyph, _, color) = endpoint_status_presentation(endpoint.status, palette);
                let width = display_width(glyph).min(rect.width);
                status_badge = Rect::new(rect.right().saturating_sub(width), rect.y, width, 1);
                put_right_text(
                    buffer,
                    rect,
                    rect.y,
                    glyph,
                    state.machine_diagnostics.badge_style(
                        endpoint,
                        palette,
                        Style::default().fg(color),
                    ),
                );
            }
            hits.machines.push(MachineHit {
                rect,
                status_badge,
                collapse_toggle: Rect::new(rect.x, rect.y, u16::from(rect.width > 1), 1),
                endpoint_id: endpoint.endpoint_id.clone(),
            });
            y = y.saturating_add(1);
        }
        if collapsed {
            continue;
        }
        let Some(snapshot) = endpoint.snapshot.as_deref() else {
            continue;
        };
        for workspace in &snapshot.workspaces {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            if y >= workspace_area.bottom() {
                break;
            }
            let rect = Rect::new(workspace_area.x, y, workspace_area.width, 1);
            let focused = active && workspace.focused;
            let selected = state.selected_workspace_id.is_some_and(|target| {
                target.matches(&endpoint.endpoint_id, &workspace.workspace_id)
            });
            let selection_background = if palette.selection_bg == ratatui::style::Color::Reset {
                palette.active_row_bg
            } else {
                palette.selection_bg
            };
            if selected {
                buffer.set_style(rect, Style::default().bg(selection_background));
            } else if focused {
                buffer.set_style(
                    rect,
                    Style::default().bg(super::sidebar::workspace_active_background(
                        palette,
                        state.selected_workspace_id.is_some(),
                    )),
                );
            }
            let stale = endpoint.status != ClientEndpointStatus::Online;
            let number = format!(" {}", workspace.number);
            let number_width = super::render::display_width(&number).min(rect.width);
            let dim = if stale {
                Modifier::DIM
            } else {
                Modifier::empty()
            };
            put_text(
                buffer,
                rect.x,
                rect.y,
                number_width,
                &number,
                Style::default()
                    .fg(if focused && !stale {
                        palette.text
                    } else {
                        palette.overlay0
                    })
                    .add_modifier(dim),
            );
            put_text(
                buffer,
                rect.x.saturating_add(number_width),
                rect.y,
                rect.width.saturating_sub(number_width),
                status_icon(workspace.agent_status, config.status_indicators),
                Style::default()
                    .fg(if stale {
                        palette.overlay0
                    } else {
                        status_color(workspace.agent_status, palette)
                    })
                    .add_modifier(dim),
            );
            hits.workspaces.push(WorkspaceHit {
                rect,
                endpoint_id: endpoint.endpoint_id.clone(),
                workspace_id: workspace.workspace_id.clone(),
                indented: false,
                group_toggle: None,
            });
            y = y.saturating_add(1);
        }
    }
    if let Some(divider_y) = divider_y {
        put_text(
            buffer,
            workspace_area.x,
            divider_y,
            workspace_area.width,
            &"─".repeat(workspace_area.width as usize),
            Style::default().fg(palette.divider_line()),
        );
    }
    super::endpoint_agents::render_collapsed(
        buffer,
        detail_area,
        state.endpoints,
        state.active_endpoint_id,
        config,
        hits,
    );
    hits.sidebar_toggle = if area.is_empty() || workspace_area.width == 0 {
        Rect::default()
    } else {
        Rect::new(
            workspace_area.x + workspace_area.width / 2,
            area.bottom().saturating_sub(1),
            1,
            1,
        )
    };
    put_text(
        buffer,
        hits.sidebar_toggle.x,
        hits.sidebar_toggle.y,
        hits.sidebar_toggle.width,
        "»",
        Style::default().fg(palette.overlay0),
    );
}

pub(super) fn render_expanded(
    buffer: &mut Buffer,
    area: Rect,
    active_snapshot: Option<&ClientShellSnapshot>,
    config: &ClientShellConfig,
    state: &mut ShellRenderState<'_>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    super::render::render_sidebar_background(buffer, area, palette);
    hits.sidebar_divider = if area.is_empty() {
        Rect::default()
    } else {
        Rect::new(area.right().saturating_sub(1), area.y, 1, area.height)
    };
    let nested = config.agents.layout == crate::config::AgentsSidebarLayout::Nested
        && active_snapshot.is_none_or(|snapshot| snapshot.agent_view_label.is_none())
        && !state.agents_elsewhere;
    // The spaces take the whole sidebar: the agents sit under them, or a
    // layout lists the agents elsewhere.
    let whole = nested || state.agents_elsewhere;
    let (workspace_area, detail_area) = if whole {
        (super::sidebar::nested_sidebar_area(area), Rect::default())
    } else {
        crate::ui::expanded_sidebar_sections(area, state.sidebar_section_split)
    };
    hits.sidebar_section_divider = if whole {
        Rect::default()
    } else {
        crate::ui::sidebar_section_divider_rect(area, state.sidebar_section_split)
    };
    // Indexed by endpoint, like `labels` below. Why the machine is left out of
    // the rows: they sit under that machine's header already.
    let nested_agents = state
        .endpoints
        .iter()
        .map(|endpoint| match endpoint.snapshot.as_deref() {
            Some(snapshot) if nested => {
                let mut rows = super::agent_sidebar::nested_agent_rows(snapshot, config, None);
                if &endpoint.endpoint_id != state.active_endpoint_id {
                    for row in rows.values_mut().flatten() {
                        row.focused = false;
                    }
                }
                rows
            }
            _ => HashMap::new(),
        })
        .collect::<Vec<_>>();
    put_text(
        buffer,
        workspace_area.x,
        workspace_area.y,
        workspace_area.width,
        " machines",
        Style::default()
            .fg(palette.overlay0)
            .add_modifier(Modifier::BOLD),
    );
    super::recording_badge::render(
        buffer,
        Rect::new(workspace_area.x, workspace_area.y, workspace_area.width, 1),
        " machines",
        active_snapshot,
        palette,
    );
    super::files_layer::render_files_switch(
        buffer,
        Rect::new(workspace_area.x, workspace_area.y, workspace_area.width, 1),
        config,
        hits,
    );

    let empty_collapsed_groups = HashSet::new();

    enum Row {
        Endpoint(usize),
        Workspace {
            endpoint: usize,
            entry: WorkspaceEntry,
        },
    }
    let mut rows = Vec::new();
    // Indexed by endpoint; built once so row measuring and drawing do not
    // rescan the panes per workspace.
    let mut labels: Vec<Option<super::space_label::SpaceLabels<'_>>> =
        Vec::with_capacity(state.endpoints.len());
    for (endpoint_index, endpoint) in state.endpoints.iter().enumerate() {
        rows.push(Row::Endpoint(endpoint_index));
        let collapsed = state.collapsed_endpoints.contains(&endpoint.endpoint_id);
        labels.push(match endpoint.snapshot.as_deref() {
            Some(snapshot) if !collapsed => Some(super::space_label::SpaceLabels::new(snapshot)),
            _ => None,
        });
        if collapsed {
            continue;
        }
        if let Some(snapshot) = endpoint.snapshot.as_deref() {
            let collapsed_groups = collapsed_groups_for_endpoint(state, &endpoint.endpoint_id)
                .unwrap_or(&empty_collapsed_groups);
            rows.extend(
                super::sidebar::workspace_entries(snapshot, collapsed_groups)
                    .into_iter()
                    .map(|entry| Row::Workspace {
                        endpoint: endpoint_index,
                        entry,
                    }),
            );
        }
    }
    let body = Rect::new(
        workspace_area.x,
        workspace_area.y.saturating_add(WORKSPACE_HEADER_ROWS),
        workspace_area.width,
        workspace_area
            .height
            .saturating_sub(WORKSPACE_HEADER_ROWS + 1),
    );
    // Why the active machine's usage only: each machine reads its own
    // agents, so two machines can list the same account.
    let body = match active_snapshot {
        Some(snapshot) if whole && !state.usage_elsewhere => {
            super::agent_usage_rows::render_above_footer(
                buffer,
                body,
                &snapshot.agent_usage,
                config,
                hits,
            )
        }
        _ => body,
    };
    hits.workspace_body = body;
    let blocks = rows
        .iter()
        .map(|row| match row {
            Row::Endpoint(_) => super::scroll::ScrollBlock {
                header: 1,
                agents: Vec::new(),
            },
            Row::Workspace { endpoint, entry } => {
                let endpoint_position = *endpoint;
                let endpoint = &state.endpoints[endpoint_position];
                let collapsed_groups = collapsed_groups_for_endpoint(state, &endpoint.endpoint_id)
                    .unwrap_or(&empty_collapsed_groups);
                endpoint
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| {
                        let workspace = snapshot.workspaces.get(entry.index)?;
                        Some(super::scroll::ScrollBlock {
                            header: super::sidebar::workspace_rows(
                                labels.get(endpoint_position)?.as_ref()?,
                                workspace,
                                super::sidebar::displayed_workspace_status(
                                    snapshot,
                                    workspace,
                                    collapsed_groups,
                                ),
                                entry.indented,
                                &config.spaces,
                            )
                            .len()
                            .max(1)
                            .min(u16::MAX as usize) as u16,
                            agents: super::agent_sidebar::nested_agent_heights(
                                nested_agents
                                    .get(endpoint_position)
                                    .and_then(|rows| rows.get(&workspace.workspace_id)),
                                config.agents.row_gap,
                            ),
                        })
                    })
                    .unwrap_or(super::scroll::ScrollBlock {
                        header: 1,
                        agents: Vec::new(),
                    })
            }
        })
        .collect::<Vec<_>>();
    let gaps = rows
        .iter()
        .enumerate()
        .map(|(index, row)| match (row, rows.get(index + 1)) {
            (
                Row::Workspace { endpoint, .. },
                Some(Row::Workspace {
                    endpoint: next_endpoint,
                    entry,
                }),
            ) if endpoint == next_endpoint => u16::from(!entry.indented) * config.spaces.row_gap,
            _ => 0,
        })
        .collect::<Vec<_>>();
    let units = super::scroll::scroll_units(&blocks, &gaps, body.height);
    let unit_heights = units.iter().map(|unit| unit.height).collect::<Vec<_>>();
    let unit_gaps = units.iter().map(|unit| unit.gap).collect::<Vec<_>>();
    let reveal_navigation = !body.is_empty() && std::mem::take(state.reveal_navigation_workspace);
    let reveal_focus = !body.is_empty() && std::mem::take(state.reveal_focused_workspace);
    if reveal_navigation || reveal_focus {
        let selected_row = rows.iter().position(|row| match row {
            Row::Workspace { endpoint, entry } => {
                let endpoint = &state.endpoints[*endpoint];
                endpoint
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| snapshot.workspaces.get(entry.index))
                    .is_some_and(|workspace| {
                        if reveal_navigation {
                            state.selected_workspace_id.is_some_and(|target| {
                                target.matches(&endpoint.endpoint_id, &workspace.workspace_id)
                            })
                        } else {
                            &endpoint.endpoint_id == state.active_endpoint_id
                                && active_snapshot.is_some_and(|snapshot| {
                                    snapshot.focused_workspace_id.as_deref()
                                        == Some(workspace.workspace_id.as_str())
                                })
                        }
                    })
            }
            Row::Endpoint(_) => false,
        });
        if let Some(target) =
            selected_row.and_then(|row| super::scroll::unit_to_reveal(&units, row, None))
        {
            *state.workspace_scroll = super::scroll::list_scroll_start_to_reveal(
                &unit_heights,
                &unit_gaps,
                body.height,
                *state.workspace_scroll,
                target,
            );
        }
    }
    if let Some((agent_endpoint, workspace_id, pane_id)) = state.reveal_agent_space.take() {
        let target_row = rows.iter().position(|row| match row {
            Row::Workspace { endpoint, entry } => {
                let endpoint = &state.endpoints[*endpoint];
                endpoint.endpoint_id == agent_endpoint
                    && endpoint
                        .snapshot
                        .as_deref()
                        .and_then(|snapshot| snapshot.workspaces.get(entry.index))
                        .is_some_and(|workspace| workspace.workspace_id == workspace_id)
            }
            Row::Endpoint(_) => false,
        });
        let target = target_row.and_then(|row| {
            let agent = match (&rows[row], pane_id) {
                (Row::Workspace { endpoint, .. }, Some(pane_id)) => nested_agents
                    .get(*endpoint)
                    .and_then(|spaces| spaces.get(&workspace_id))
                    .and_then(|agents| agents.iter().position(|agent| agent.pane_id == pane_id)),
                _ => None,
            };
            super::scroll::unit_to_reveal(&units, row, agent)
        });
        if let Some(target) = target.filter(|_| !body.is_empty()) {
            *state.workspace_scroll = super::scroll::list_scroll_start_to_reveal(
                &unit_heights,
                &unit_gaps,
                body.height,
                *state.workspace_scroll,
                target,
            );
        }
    }
    let metrics = super::scroll::list_scroll_metrics(
        &unit_heights,
        &unit_gaps,
        body.height,
        *state.workspace_scroll,
    );
    hits.workspace_max_scroll = metrics.max_offset_from_bottom;
    hits.workspace_scroll_metrics = Some(metrics);
    *state.workspace_scroll = metrics
        .max_offset_from_bottom
        .saturating_sub(metrics.offset_from_bottom);
    let show_scrollbar = metrics.max_offset_from_bottom > 0 && body.width > 1;
    let content_width = body.width.saturating_sub(u16::from(show_scrollbar));
    let recording_spaces: Vec<_> = state
        .endpoints
        .iter()
        .map(|endpoint| {
            endpoint
                .snapshot
                .as_deref()
                .map(super::recording_badge::recording_spaces)
                .unwrap_or_default()
        })
        .collect();
    let mut y = body.y;
    let mut drawn_row = None;
    for unit in units.iter().skip(*state.workspace_scroll) {
        if drawn_row == Some(unit.row) {
            continue;
        }
        drawn_row = Some(unit.row);
        let row_index = unit.row;
        let Some(row) = rows.get(row_index) else {
            continue;
        };
        match row {
            Row::Endpoint(index) => {
                if y >= body.bottom() {
                    break;
                }
                let endpoint = &state.endpoints[*index];
                let rect = Rect::new(body.x, y, content_width, 1);
                let collapsed = state.collapsed_endpoints.contains(&endpoint.endpoint_id);
                let marker = if collapsed { "▸" } else { "▾" };
                let status_badge = render_endpoint_row(
                    buffer,
                    rect,
                    marker,
                    endpoint,
                    collapsed && &endpoint.endpoint_id == state.active_endpoint_id,
                    state.machine_diagnostics,
                    palette,
                );
                hits.machines.push(MachineHit {
                    rect,
                    status_badge,
                    collapse_toggle: Rect::new(
                        rect.x.saturating_add(1),
                        rect.y,
                        u16::from(rect.width > 1),
                        1,
                    ),
                    endpoint_id: endpoint.endpoint_id.clone(),
                });
                y = y
                    .saturating_add(1)
                    .saturating_add(gaps.get(row_index).copied().unwrap_or(0));
            }
            Row::Workspace { endpoint, entry } => {
                let endpoint_position = endpoint;
                let endpoint = &state.endpoints[*endpoint];
                let Some(snapshot) = endpoint.snapshot.as_deref() else {
                    continue;
                };
                let Some(workspace) = snapshot.workspaces.get(entry.index) else {
                    continue;
                };
                let collapsed_groups = collapsed_groups_for_endpoint(state, &endpoint.endpoint_id)
                    .unwrap_or(&empty_collapsed_groups);
                let status = super::sidebar::displayed_workspace_status(
                    snapshot,
                    workspace,
                    collapsed_groups,
                );
                let Some(Some(row_labels)) = labels.get(*endpoint_position) else {
                    continue;
                };
                let tokens = super::sidebar::workspace_rows(
                    row_labels,
                    workspace,
                    status,
                    entry.indented,
                    &config.spaces,
                );
                let height = (tokens.len().max(1).min(u16::MAX as usize) as u16).min(body.height);
                let agents = nested_agents
                    .get(*endpoint_position)
                    .and_then(|rows| rows.get(&workspace.workspace_id));
                let gap = gaps.get(row_index).copied().unwrap_or(0);
                if y >= body.bottom() {
                    break;
                }
                if let Some(first_agent) = unit.agent {
                    // The space's own rows scrolled above; its agents go on here.
                    let endpoint_id = &endpoint.endpoint_id;
                    let agents_bottom = super::agent_sidebar::render_nested_agents(
                        buffer,
                        Rect::new(body.x, body.y, content_width, body.height),
                        y,
                        2 + super::sidebar::nested_agent_indent(entry),
                        agents,
                        first_agent,
                        config,
                        |rect, row| {
                            hits.endpoint_agents.push((
                                rect,
                                endpoint_id.clone(),
                                row.pane_id.clone(),
                            ))
                        },
                    );
                    if endpoint.status != ClientEndpointStatus::Online && agents_bottom > y {
                        buffer.set_style(
                            Rect::new(body.x, y, content_width, agents_bottom - y),
                            Style::default()
                                .fg(palette.overlay0)
                                .add_modifier(Modifier::DIM),
                        );
                    }
                    y = agents_bottom.saturating_add(gap);
                    continue;
                }
                let split = units
                    .iter()
                    .any(|other| other.row == row_index && other.agent.is_some());
                let block_height = if split {
                    height
                } else {
                    height
                        .saturating_add(super::agent_sidebar::nested_agent_lines(
                            agents,
                            config.agents.row_gap,
                        ))
                        .min(body.height)
                };
                if y.saturating_add(block_height) > body.bottom() {
                    break;
                }
                let rect = Rect::new(body.x, y, content_width, height);
                let nested = Rect::new(
                    rect.x.saturating_add(2),
                    rect.y,
                    rect.width.saturating_sub(2),
                    rect.height,
                );
                let endpoint_active = &endpoint.endpoint_id == state.active_endpoint_id;
                let selected = state.selected_workspace_id.is_some_and(|target| {
                    target.matches(&endpoint.endpoint_id, &workspace.workspace_id)
                });
                super::sidebar::render_workspace_rows(
                    buffer,
                    nested,
                    status,
                    config.status_indicators,
                    entry,
                    tokens,
                    endpoint_active && workspace.focused,
                    selected,
                    state.selected_workspace_id.is_some(),
                    false,
                    palette,
                );
                if recording_spaces
                    .get(*endpoint_position)
                    .is_some_and(|spaces| spaces.contains(workspace.workspace_id.as_str()))
                {
                    super::recording_badge::render_space_mark(buffer, nested, palette);
                }
                if endpoint.status != ClientEndpointStatus::Online {
                    buffer.set_style(
                        rect,
                        Style::default()
                            .fg(palette.overlay0)
                            .add_modifier(Modifier::DIM),
                    );
                }
                let group_toggle = super::sidebar::render_parent_group_toggle(
                    buffer,
                    rect,
                    snapshot,
                    entry.index,
                    collapsed_groups,
                    palette,
                );
                hits.workspaces.push(WorkspaceHit {
                    rect,
                    endpoint_id: endpoint.endpoint_id.clone(),
                    workspace_id: workspace.workspace_id.clone(),
                    indented: entry.indented,
                    group_toggle,
                });
                let endpoint_id = &endpoint.endpoint_id;
                let agents_top = y.saturating_add(height);
                let agents_bottom = super::agent_sidebar::render_nested_agents(
                    buffer,
                    Rect::new(body.x, body.y, content_width, body.height),
                    agents_top,
                    // Spaces sit two columns right of their machine header.
                    2 + super::sidebar::nested_agent_indent(entry),
                    agents,
                    0,
                    config,
                    |rect, row| {
                        hits.endpoint_agents
                            .push((rect, endpoint_id.clone(), row.pane_id.clone()))
                    },
                );
                if endpoint.status != ClientEndpointStatus::Online && agents_bottom > agents_top {
                    buffer.set_style(
                        Rect::new(
                            body.x,
                            agents_top,
                            content_width,
                            agents_bottom - agents_top,
                        ),
                        Style::default()
                            .fg(palette.overlay0)
                            .add_modifier(Modifier::DIM),
                    );
                }
                y = agents_bottom.saturating_add(gap);
            }
        }
    }
    if show_scrollbar {
        let track = Rect::new(body.right().saturating_sub(1), body.y, 1, body.height);
        hits.workspace_scrollbar = track;
        super::scroll::render_list_scrollbar(buffer, track, metrics, palette);
    }

    let footer_y = workspace_area.bottom().saturating_sub(1);
    let footer_area = super::sidebar::nested_footer_area(workspace_area, whole);
    if config.mouse_capture {
        let label = format!(" new · {}", active_endpoint_label(state));
        hits.new_workspace = Rect::new(
            workspace_area.x,
            footer_y,
            display_width(&label).min(workspace_area.width),
            u16::from(workspace_area.height > 0),
        );
        put_text(
            buffer,
            workspace_area.x,
            footer_y,
            workspace_area.width,
            &label,
            Style::default().fg(palette.overlay0),
        );
        let attention = active_snapshot.is_some_and(super::global_menu::global_menu_attention);
        let width = if attention { 8 } else { 6 }.min(footer_area.width);
        hits.global_launcher = Rect::new(
            footer_area.right().saturating_sub(width),
            footer_y,
            width,
            1,
        );
        put_right_text(
            buffer,
            footer_area,
            footer_y,
            if attention { "● menu" } else { "menu" },
            Style::default().fg(if attention {
                palette.accent
            } else {
                palette.overlay0
            }),
        );
    }
    if !whole {
        super::endpoint_agents::render_expanded(
            buffer,
            detail_area,
            active_snapshot.and_then(|snapshot| snapshot.agent_view_label.as_deref()),
            active_snapshot
                .filter(|_| !state.usage_elsewhere)
                .map_or(&[], |snapshot| snapshot.agent_usage.as_slice()),
            state.endpoints,
            state.active_endpoint_id,
            config,
            state.agent_scroll,
            hits,
        );
    }
    hits.sidebar_toggle = Rect::new(
        area.right().saturating_sub(2),
        area.bottom().saturating_sub(1),
        u16::from(area.width > 1),
        u16::from(area.height > 0),
    );
    put_text(
        buffer,
        hits.sidebar_toggle.x,
        hits.sidebar_toggle.y,
        hits.sidebar_toggle.width,
        "«",
        Style::default().fg(palette.overlay0),
    );
}

fn active_endpoint_label<'a>(state: &'a ShellRenderState<'_>) -> &'a str {
    state
        .endpoints
        .iter()
        .find(|endpoint| &endpoint.endpoint_id == state.active_endpoint_id)
        .map_or("Local", |endpoint| endpoint.label.as_str())
}

fn render_endpoint_row(
    buffer: &mut Buffer,
    rect: Rect,
    marker: &str,
    endpoint: &ClientShellEndpoint,
    highlighted: bool,
    auth: &super::machine_diagnostics::MachineDiagnostics,
    palette: &Palette,
) -> Rect {
    if highlighted {
        buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
    }
    let (glyph, state, color) = endpoint_status_presentation(endpoint.status, palette);
    let state = if endpoint.status == ClientEndpointStatus::Online {
        ""
    } else {
        state
    };
    let signal = if auth.required_for(endpoint) {
        "! auth".to_owned()
    } else if endpoint.status == ClientEndpointStatus::Attention {
        "! error".to_owned()
    } else if endpoint.endpoint_id.is_local() {
        String::new()
    } else if state.is_empty() {
        glyph.to_owned()
    } else {
        format!("{glyph} {state}")
    };
    let signal_width = display_width(&signal).min(rect.width);
    put_text(
        buffer,
        rect.x,
        rect.y,
        rect.width.saturating_sub(signal_width.saturating_add(1)),
        &format!(" {marker} {}", endpoint.label),
        Style::default()
            .fg(
                if matches!(endpoint.status, ClientEndpointStatus::Disabled) {
                    palette.overlay0
                } else {
                    palette.text
                },
            )
            .add_modifier(Modifier::BOLD),
    );
    put_right_text(
        buffer,
        rect,
        rect.y,
        &signal,
        auth.badge_style(endpoint, palette, Style::default().fg(color)),
    );
    Rect::new(
        rect.right().saturating_sub(signal_width),
        rect.y,
        signal_width,
        1,
    )
}
