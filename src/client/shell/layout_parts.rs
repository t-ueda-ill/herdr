//! Draws what a chosen layout adds around the shell's own parts: painted
//! frames, stack tab strips, the layer switch, the usage, the agents, the
//! status bar, and a place for the files while they are closed.
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::app::state::Palette;
use crate::screen_layout::model::{Axis, BuiltinView, Paint, Side, Token, ViewRef};
use crate::screen_layout::resolve::{FrameRegion, Resolved, StripRegion};

use super::render::{display_width, put_right_text, put_text};
use super::{ClientShellConfig, ClientShellLayout, ClientShellSnapshot, ShellHitMap};

pub(super) struct PartsContext<'a> {
    pub(super) layout: &'a ClientShellLayout,
    /// The layout places the whole sidebar, which folds and is dragged as
    /// the shell's own.
    pub(super) whole_sidebar: bool,
    pub(super) files_layer: bool,
    pub(super) snapshot: &'a ClientShellSnapshot,
    pub(super) config: &'a ClientShellConfig,
}

/// Draws the layout's own parts after the shell drew its sidebar, tabs and
/// terminals into the cut's places.
pub(super) fn render_parts(
    buffer: &mut Buffer,
    cut: &Resolved,
    context: PartsContext<'_>,
    agent_scroll: &mut usize,
    hits: &mut ShellHitMap,
) {
    let config = context.config;
    if !context.whole_sidebar {
        trim_space_list(
            buffer,
            context.layout.sidebar,
            cut.builtin(BuiltinView::LayerSwitch).is_some(),
            &config.palette,
            hits,
        );
    }
    let usage_part = cut.builtin(BuiltinView::Usage).is_some();
    for slot in &cut.slots {
        let ViewRef::Builtin(view) = &slot.view else {
            continue;
        };
        let rect = slot.rect;
        match view {
            BuiltinView::LayerSwitch => {
                render_layer_switch(buffer, rect, context.files_layer, config, hits);
            }
            BuiltinView::Usage => {
                super::agent_usage_rows::render(
                    buffer,
                    rect,
                    &context.snapshot.agent_usage,
                    config,
                    hits,
                );
            }
            BuiltinView::Agents => super::agent_sidebar::render_agent_panel(
                buffer,
                rect,
                context.snapshot,
                if usage_part {
                    &[]
                } else {
                    &context.snapshot.agent_usage
                },
                config,
                agent_scroll,
                hits,
            ),
            BuiltinView::Status => render_status(buffer, rect, &config.palette),
            BuiltinView::Tabs if slot.options.vertical == Some(true) => {
                render_tab_column(
                    buffer,
                    rect,
                    context.snapshot,
                    slot.options.numbers,
                    0,
                    config,
                    hits,
                );
            }
            BuiltinView::Spaces if slot.options.numbers || !slot.options.colors.is_empty() => {
                mark_spaces(buffer, rect, &slot.options, context.snapshot, config, hits);
            }
            BuiltinView::Files if context.layout.files_region != Some(rect) => {
                render_files_closed(buffer, rect, config, hits);
            }
            _ => {}
        }
    }
    render_strips(buffer, cut, &config.palette);
    render_dividers(buffer, cut, &config.palette);
}

pub(super) struct ViewsContext<'a> {
    pub(super) cache: &'a crate::screen_layout::plugin_cache::PluginCache,
    pub(super) advertised: bool,
    pub(super) clock_ms: u128,
    pub(super) palette: &'a Palette,
}

/// Draws each plugin view in its slot.
pub(super) fn render_plugin_views(
    buffer: &mut Buffer,
    cut: &Resolved,
    context: ViewsContext<'_>,
    uis: &mut super::layout_views::ViewUis,
    hits: &mut Vec<super::layout_views::ViewHit>,
) {
    for slot in &cut.slots {
        if !matches!(slot.view, ViewRef::Plugin { .. }) {
            continue;
        }
        let name = slot.view.name();
        let held = context.cache.view(&name);
        let ui = uis.entry(name.clone()).or_default();
        super::layout_views::render_view(
            buffer,
            slot.rect,
            super::layout_views::ViewDraw {
                name: &name,
                held,
                advertised: context.advertised,
                clock_ms: context.clock_ms,
                palette: context.palette,
                compact: slot.options.compact,
                vertical: slot.options.vertical,
            },
            ui,
            hits,
        );
    }
}

/// The theme colour a layout names.
pub(super) fn paint_color(paint: Paint, palette: &Palette) -> Color {
    match paint {
        Paint::Rgb(rgb) => Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8),
        Paint::Token(token) => token_color(token, palette),
    }
}

fn token_color(token: Token, palette: &Palette) -> Color {
    match token {
        Token::Bg => Color::Reset,
        Token::Rail => palette.sidebar_bg,
        Token::Panel => palette.panel_bg,
        Token::Border => palette.surface_dim,
        Token::Text => palette.text,
        Token::Muted => palette.overlay0,
        Token::Accent => palette.accent,
        Token::Selected => palette.active_row_bg,
        Token::Hover => palette.surface1,
    }
}

/// Paints each frame's background, border and title, outer frames first.
pub(super) fn paint_frames(buffer: &mut Buffer, resolved: &Resolved, palette: &Palette) {
    for frame in &resolved.frames {
        paint_frame(buffer, frame, palette);
    }
}

fn paint_frame(buffer: &mut Buffer, frame: &FrameRegion, palette: &Palette) {
    let area = frame.rect.intersection(buffer.area);
    if area.is_empty() {
        return;
    }
    let background = frame
        .look
        .background
        .map(|paint| paint_color(paint, palette));
    if let Some(bg) = background {
        buffer.set_style(area, Style::default().bg(bg));
    }
    let Some(border) = frame.look.border else {
        return;
    };
    let style = Style::default().fg(paint_color(border.color, palette));
    let edges = border.edges;
    // Why rounded only with a radius: the window rounds those corners, and
    // square ones match the shell's own lines.
    let (top_left, top_right, bottom_left, bottom_right) = if frame.look.radius > 0. {
        ("╭", "╮", "╰", "╯")
    } else {
        ("┌", "┐", "└", "┘")
    };
    let (left, right) = (area.x, area.right().saturating_sub(1));
    let (top, bottom) = (area.y, area.bottom().saturating_sub(1));
    let mut set = |x: u16, y: u16, symbol: &str| {
        buffer[(x, y)].set_symbol(symbol).set_style(style);
    };
    if edges.top {
        for x in left..=right {
            set(x, top, "─");
        }
    }
    if edges.bottom {
        for x in left..=right {
            set(x, bottom, "─");
        }
    }
    if edges.left {
        for y in top..=bottom {
            set(left, y, "│");
        }
    }
    if edges.right {
        for y in top..=bottom {
            set(right, y, "│");
        }
    }
    if edges.top && edges.left {
        set(left, top, top_left);
    }
    if edges.top && edges.right {
        set(right, top, top_right);
    }
    if edges.bottom && edges.left {
        set(left, bottom, bottom_left);
    }
    if edges.bottom && edges.right {
        set(right, bottom, bottom_right);
    }
    if let Some(title) = frame.title.as_deref().filter(|_| edges.top) {
        let x = left.saturating_add(2);
        let room = right.saturating_sub(x).saturating_sub(1);
        put_text(
            buffer,
            x,
            top,
            room,
            &format!(" {title} "),
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        );
    }
}

/// Draws the line of each boundary that drags and has no border to show it.
pub(super) fn render_dividers(buffer: &mut Buffer, resolved: &Resolved, palette: &Palette) {
    let style = Style::default().fg(palette.divider_line());
    for divider in resolved.dividers.iter().filter(|divider| divider.line) {
        let symbol = match divider.axis {
            Axis::Row => "│",
            Axis::Column => "─",
        };
        let area = divider.rect.intersection(buffer.area);
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                buffer[(x, y)].set_symbol(symbol).set_style(style);
            }
        }
    }
}

/// Draws each stack's tabs: the shown one bold on the selected colour.
pub(super) fn render_strips(buffer: &mut Buffer, resolved: &Resolved, palette: &Palette) {
    for strip in &resolved.strips {
        render_strip(buffer, strip, palette);
    }
}

fn render_strip(buffer: &mut Buffer, strip: &StripRegion, palette: &Palette) {
    let area = strip.rect.intersection(buffer.area);
    if area.is_empty() {
        return;
    }
    buffer.set_style(area, Style::default().bg(palette.panel_bg));
    for tab in &strip.tabs {
        let rect = tab.rect.intersection(buffer.area);
        if rect.is_empty() {
            continue;
        }
        let shown = !strip.folded && tab.child == strip.active;
        let style = if shown {
            Style::default()
                .fg(palette.text)
                .bg(palette.active_row_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.overlay0).bg(palette.panel_bg)
        };
        buffer.set_style(rect, style);
        let label = match strip.side {
            Side::Top | Side::Bottom => format!(" {} ", tab.label),
            Side::Left | Side::Right => format!(" {}", tab.label),
        };
        put_text(buffer, rect.x, rect.y, rect.width, &label, style);
    }
}

/// Takes the sidebar's own edge, fold toggle and, when the layout has a
/// layer switch, its heading and files switch off the space list a layout
/// placed. Why:
/// the layout draws its own edges and sizes the list, so these would be
/// doubled or move nothing.
fn trim_space_list(
    buffer: &mut Buffer,
    area: Rect,
    layer_switch: bool,
    palette: &Palette,
    hits: &mut ShellHitMap,
) {
    let area = area.intersection(buffer.area);
    if area.is_empty() {
        return;
    }
    let blank = |buffer: &mut Buffer, rect: Rect| {
        let rect = rect.intersection(area);
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                buffer[(x, y)]
                    .set_symbol(" ")
                    .set_style(Style::default().bg(palette.sidebar_bg));
            }
        }
    };
    blank(
        buffer,
        Rect::new(area.right().saturating_sub(1), area.y, 1, area.height),
    );
    blank(buffer, hits.sidebar_toggle);
    hits.sidebar_divider = Rect::default();
    hits.sidebar_toggle = Rect::default();
    if layer_switch {
        // Why the heading goes too: the layer switch names the spaces
        // already. A recording mark after it stays.
        blank(
            buffer,
            Rect::new(area.x, area.y, display_width(" spaces"), 1),
        );
        if !hits.sidebar_files_layer.intersection(area).is_empty() {
            blank(buffer, hits.sidebar_files_layer);
            hits.sidebar_files_layer = Rect::default();
        }
    }
}

/// The switch between the spaces and the files on one row.
pub(super) fn render_layer_switch(
    buffer: &mut Buffer,
    area: Rect,
    files_layer: bool,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) {
    if area.is_empty() {
        return;
    }
    let palette = &config.palette;
    let row = Rect::new(area.x, area.y, area.width, 1);
    let on = Style::default()
        .fg(palette.text)
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    let off = Style::default().fg(palette.overlay0);
    let spaces = " spaces";
    let files = super::files_layer::FILES_LAYER_LABEL;
    put_text(
        buffer,
        row.x,
        row.y,
        row.width,
        spaces,
        if files_layer { off } else { on },
    );
    put_right_text(
        buffer,
        row,
        row.y,
        files,
        if files_layer { on } else { off },
    );
    if config.mouse_capture {
        let files_width = display_width(files).min(row.width);
        hits.sidebar_spaces_layer =
            Rect::new(row.x, row.y, display_width(spaces).min(row.width), 1);
        hits.sidebar_files_layer = Rect::new(
            row.right().saturating_sub(files_width),
            row.y,
            files_width,
            1,
        );
    }
}

/// The files part while the files are closed: a row that opens them.
pub(super) fn render_files_closed(
    buffer: &mut Buffer,
    area: Rect,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) {
    if area.is_empty() {
        return;
    }
    let palette = &config.palette;
    let label = " files";
    put_text(
        buffer,
        area.x,
        area.y,
        area.width,
        label,
        Style::default()
            .fg(palette.overlay0)
            .add_modifier(Modifier::BOLD),
    );
    if config.mouse_capture && hits.sidebar_files_layer.is_empty() {
        hits.sidebar_files_layer =
            Rect::new(area.x, area.y, display_width(label).min(area.width), 1);
    }
}

/// A status bar with nothing to say: its colour, so the layout keeps its
/// shape. The mode bar draws over it in the other modes.
pub(super) fn render_status(buffer: &mut Buffer, area: Rect, palette: &Palette) {
    let area = area.intersection(buffer.area);
    if !area.is_empty() {
        buffer.set_style(area, Style::default().bg(palette.panel_bg));
    }
}

/// The focused space's tabs down a column, then the new-tab button, in
/// place of the row the shell drew there. Returns the first free row.
pub(in crate::client::shell) fn render_tab_column(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    numbers: bool,
    reserve: u16,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) -> u16 {
    let palette = &config.palette;
    let area = area.intersection(buffer.area);
    if area.is_empty() {
        return area.y;
    }
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            buffer[(x, y)]
                .set_symbol(" ")
                .set_style(Style::default().bg(palette.panel_bg));
        }
    }
    let inside = |rect: &Rect| !rect.intersection(area).is_empty();
    hits.tabs.retain(|(rect, _)| !inside(rect));
    for hit in [
        &mut hits.new_tab,
        &mut hits.tab_scroll_left,
        &mut hits.tab_scroll_right,
    ] {
        if inside(hit) {
            *hit = Rect::default();
        }
    }
    let tabs: Vec<_> = snapshot
        .tabs
        .iter()
        .filter(|tab| Some(tab.workspace_id.as_str()) == snapshot.focused_workspace_id.as_deref())
        .collect();
    // Why a window around the focused tab: with more tabs than rows, the
    // focused one, the new-tab row and the `reserve` rows below stay seen.
    let fit = usize::from(
        area.height
            .saturating_sub(u16::from(config.mouse_capture))
            .saturating_sub(reserve)
            .max(1),
    );
    let focused = tabs.iter().position(|tab| tab.focused).unwrap_or(0);
    let start = (focused + 1).saturating_sub(fit);
    let mut y = area.y;
    for tab in tabs.iter().skip(start).take(fit) {
        if y >= area.bottom() {
            return y;
        }
        let row = Rect::new(area.x, y, area.width, 1);
        let style = if tab.focused {
            Style::default()
                .fg(palette.accent_foreground())
                .bg(palette.accent)
        } else {
            Style::default().fg(palette.overlay1).bg(palette.panel_bg)
        };
        buffer.set_style(row, style);
        put_text(
            buffer,
            row.x + 1,
            y,
            row.width.saturating_sub(2),
            &super::render::tab_label(tab, numbers),
            style,
        );
        hits.tabs.push((row, tab.tab_id.clone()));
        y += 1;
    }
    if config.mouse_capture && y < area.bottom() {
        hits.new_tab = Rect::new(area.x, y, area.width.min(3), 1);
        put_text(
            buffer,
            area.x,
            y,
            hits.new_tab.width,
            " + ",
            Style::default().fg(palette.overlay1).bg(palette.panel_bg),
        );
        y += 1;
    }
    y
}

/// Numbers the spaces in the list and marks each with its colour: the
/// number takes the colour, or a stripe does without numbers. Why by the
/// space's number: a mark stays with its space as the list scrolls.
fn mark_spaces(
    buffer: &mut Buffer,
    area: Rect,
    options: &crate::screen_layout::model::SlotOptions,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    hits: &ShellHitMap,
) {
    for hit in hits
        .workspaces
        .iter()
        .filter(|hit| !hit.rect.intersection(area).is_empty())
    {
        let Some(number) = snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == hit.workspace_id)
            .map(|workspace| workspace.number)
        else {
            continue;
        };
        let color = (!options.colors.is_empty())
            .then(|| options.colors[number.saturating_sub(1) % options.colors.len()])
            .map(|rgb| Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8));
        let base = buffer[(hit.rect.x, hit.rect.y)].style();
        let style = base.fg(color.unwrap_or(config.palette.overlay1));
        let mark = if options.numbers {
            number.to_string()
        } else {
            "▌".to_string()
        };
        let width = display_width(&mark).min(hit.rect.width);
        put_text(buffer, hit.rect.x, hit.rect.y, width, &mark, style);
    }
}

/// The options of the cut's tabs slot.
pub(in crate::client::shell) fn tab_options(
    cut: Option<&Resolved>,
) -> crate::screen_layout::model::SlotOptions {
    cut.and_then(|cut| {
        cut.slots
            .iter()
            .find(|slot| slot.view == ViewRef::Builtin(BuiltinView::Tabs))
    })
    .map(|slot| slot.options.clone())
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen_layout::model::{Border, Edges, Look};

    fn rows(buffer: &Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_frame_draws_its_edges_its_corners_and_its_title() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 12, 3));
        let look = Look {
            border: Some(Border {
                width: 1.,
                color: Paint::Token(Token::Border),
                edges: Edges::ALL,
            }),
            radius: 4.,
            ..Look::default()
        };
        paint_frame(
            &mut buffer,
            &FrameRegion {
                rect: Rect::new(0, 0, 12, 3),
                look,
                title: Some("PRs".into()),
            },
            &Palette::catppuccin(),
        );
        assert_eq!(
            rows(&buffer),
            vec!["╭─ PRs ────╮", "│          │", "╰──────────╯"]
        );
    }

    #[test]
    fn a_frame_with_only_a_right_edge_draws_a_line() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 2));
        let look = Look {
            border: Some(Border {
                width: 1.,
                color: Paint::Rgb(0x112233),
                edges: Edges {
                    right: true,
                    ..Edges::default()
                },
            }),
            ..Look::default()
        };
        paint_frame(
            &mut buffer,
            &FrameRegion {
                rect: Rect::new(0, 0, 4, 2),
                look,
                title: None,
            },
            &Palette::catppuccin(),
        );
        assert_eq!(rows(&buffer), vec!["   │", "   │"]);
        assert_eq!(buffer[(3, 0)].fg, Color::Rgb(0x11, 0x22, 0x33));
    }
}
