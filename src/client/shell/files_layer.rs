//! The sidebar's two layers, spaces and files. The files layer gives the
//! sidebar to the files workbench and keeps two rows above it: the layer
//! switch, and the space the files belong to, drawn like its row in the
//! space list so the reader knows where they are.
use super::render::{display_width, put_right_text, put_text};
use super::*;

/// The label of the inactive layer on the right of the space list header.
pub(super) const FILES_LAYER_LABEL: &str = "files ";
const SPACES_LAYER_LABEL: &str = " spaces";

/// Draws the right-aligned `files` switch in the space list header and
/// records its hit. Why right-aligned: the left of the header already
/// carries the list title and the recording badge.
pub(super) fn render_files_switch(
    buffer: &mut Buffer,
    header: Rect,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) {
    if header.height == 0 || header.width < 16 {
        return;
    }
    let width = display_width(FILES_LAYER_LABEL);
    put_right_text(
        buffer,
        header,
        header.y,
        FILES_LAYER_LABEL,
        Style::default().fg(config.palette.overlay0),
    );
    if config.mouse_capture {
        hits.sidebar_files_layer =
            Rect::new(header.right().saturating_sub(width), header.y, width, 1);
    }
}

/// Blocked agents outside the space the files belong to, over every
/// machine the client shows.
fn blocked_elsewhere(
    snapshot: &ClientShellSnapshot,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
) -> usize {
    let count = |snapshot: &ClientShellSnapshot, current: Option<&str>| {
        snapshot
            .agents
            .iter()
            .filter(|agent| {
                agent.agent_status == crate::api::schema::AgentStatus::Blocked
                    && Some(agent.workspace_id.as_str()) != current
            })
            .count()
    };
    let current = snapshot.focused_workspace_id.as_deref();
    let others = endpoints
        .iter()
        .filter(|endpoint| &endpoint.endpoint_id != active_endpoint_id)
        .filter_map(|endpoint| endpoint.snapshot.as_deref())
        .map(|snapshot| count(snapshot, None))
        .sum::<usize>();
    count(snapshot, current) + others
}

/// Draws the files layer's chrome in the expanded sidebar `area`: the layer
/// switch, the current space row, the collapse toggle and the width divider.
/// The files themselves are drawn into the region below by the workbench.
pub(super) fn render_files_layer_chrome(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    super::render::render_sidebar_background(buffer, area, palette);
    if area.is_empty() {
        return;
    }
    hits.sidebar_divider = Rect::new(area.right().saturating_sub(1), area.y, 1, area.height);
    let content = Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height);

    let blocked = blocked_elsewhere(snapshot, endpoints, active_endpoint_id);
    let spaces_label = if blocked > 0 {
        format!(
            "{SPACES_LAYER_LABEL} {}{blocked}",
            status_icon(
                crate::api::schema::AgentStatus::Blocked,
                config.status_indicators
            )
        )
    } else {
        SPACES_LAYER_LABEL.to_owned()
    };
    let spaces_width = display_width(&spaces_label).min(content.width);
    put_text(
        buffer,
        content.x,
        content.y,
        spaces_width,
        SPACES_LAYER_LABEL,
        Style::default().fg(palette.overlay0),
    );
    if blocked > 0 {
        let badge_x = content.x + display_width(SPACES_LAYER_LABEL) + 1;
        put_text(
            buffer,
            badge_x,
            content.y,
            content.right().saturating_sub(badge_x),
            &spaces_label[SPACES_LAYER_LABEL.len() + 1..],
            Style::default()
                .fg(status_color(
                    crate::api::schema::AgentStatus::Blocked,
                    palette,
                ))
                .add_modifier(Modifier::BOLD),
        );
    }
    put_right_text(
        buffer,
        content,
        content.y,
        FILES_LAYER_LABEL,
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
    );
    if config.mouse_capture {
        hits.sidebar_spaces_layer = Rect::new(content.x, content.y, spaces_width, 1);
    }

    let row = Rect::new(content.x, content.y.saturating_add(1), content.width, 1);
    if row.y < content.bottom() {
        render_current_space_row(buffer, row, snapshot, config);
        if config.mouse_capture {
            hits.files_space_row = row;
        }
    }

    hits.sidebar_toggle = Rect::new(
        area.right().saturating_sub(2),
        area.bottom().saturating_sub(1),
        u16::from(area.width > 1),
        1,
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

/// The focused space's first space-list row on one line, its branch or
/// location appended when the configured rows put it on a later line, and a
/// `▾` marking the row as the way to pick another space. Why the space-list
/// tokens: the same icon and name as in the other layer tell the reader the
/// files belong to that space.
fn render_current_space_row(
    buffer: &mut Buffer,
    row: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
) {
    let palette = &config.palette;
    let Some(workspace) = snapshot
        .focused_workspace_id
        .as_deref()
        .and_then(|id| snapshot.workspaces.iter().find(|w| w.workspace_id == id))
    else {
        put_text(
            buffer,
            row.x,
            row.y,
            row.width,
            " no space",
            Style::default().fg(palette.overlay0),
        );
        return;
    };
    let labels = super::space_label::SpaceLabels::following_focus(snapshot);
    let rows = super::sidebar::workspace_rows(
        &labels,
        workspace,
        workspace.agent_status,
        false,
        &config.spaces,
    );
    let mut tokens = rows.first().cloned().unwrap_or_default();
    let shows_branch = tokens
        .iter()
        .any(|token| matches!(token.kind, crate::ui::ResolvedTokenKind::Branch(_)));
    if !shows_branch && labels.off_host_label(workspace).is_none() {
        if let Some(branch) = rows
            .iter()
            .skip(1)
            .flatten()
            .find(|token| matches!(token.kind, crate::ui::ResolvedTokenKind::Branch(_)))
        {
            tokens.push(branch.clone());
        }
    }
    let marker = " ▾";
    let marker_width = display_width(marker);
    let text_area = Rect::new(
        row.x.saturating_add(1),
        row.y,
        row.width.saturating_sub(1 + marker_width),
        1,
    );
    // Why the branch goes first: the name says which space this is, and a
    // row cut in both reads as neither.
    let texts = tokens
        .iter()
        .filter_map(|token| match &token.kind {
            crate::ui::ResolvedTokenKind::Workspace(text)
            | crate::ui::ResolvedTokenKind::Branch(text) => Some(display_width(text)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let icon = if tokens
        .iter()
        .any(|token| matches!(token.kind, crate::ui::ResolvedTokenKind::StateIcon))
    {
        2
    } else {
        0
    };
    let separators = 3 * texts.len().saturating_sub(1) as u16;
    let needed = icon + texts.iter().sum::<u16>() + separators;
    if needed > text_area.width {
        tokens.retain(|token| !matches!(token.kind, crate::ui::ResolvedTokenKind::Branch(_)));
    }
    let status = workspace.agent_status;
    let spans = crate::ui::resolved_token_spans(
        &tokens,
        (
            status_icon(status, config.status_indicators),
            Style::default().fg(status_color(status, palette)),
        ),
        Style::default().fg(status_color(status, palette)),
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
        Style::default().fg(palette.mauve),
        Style::default().fg(palette.overlay1),
        palette,
        text_area.width as usize,
    );
    ratatui::widgets::Widget::render(
        ratatui::widgets::Paragraph::new(ratatui::text::Line::from(spans)),
        text_area,
        buffer,
    );
    put_right_text(
        buffer,
        row,
        row.y,
        marker,
        Style::default().fg(palette.accent),
    );
    buffer.set_style(row, Style::default().bg(palette.active_row_bg));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(snapshot: &ClientShellSnapshot) -> String {
        let config = ClientShellConfig::from_config(&crate::config::Config::default());
        let area = Rect::new(0, 0, 60, 1);
        let mut buffer = Buffer::empty(area);
        render_current_space_row(&mut buffer, area, snapshot, &config);
        (0..area.width)
            .map(|x| buffer[(x, 0)].symbol())
            .collect::<String>()
    }

    #[test]
    fn header_names_the_focused_local_pane_not_its_ssh_neighbour() {
        let mut s = super::super::tests::snapshot();
        s.workspaces[0].label = "dev_host".into();
        let mut ssh = s.panes[0].clone();
        ssh.pane_id = "pane_ssh".into();
        ssh.focused = false;
        ssh.ssh_host = Some("dev_host".into());
        ssh.foreground_cwd = Some("/home/u".into());
        s.panes.insert(0, ssh);
        s.workspaces[0].pane_git = Some(crate::protocol::ClientShellPaneGit {
            branch: Some("local-branch".into()),
            ahead_behind: None,
        });
        let text = header(&s);
        assert!(text.contains("dev_host") && !text.contains("[s]"), "{text}");
        assert!(text.contains("local-branch"), "{text}");
    }
}
