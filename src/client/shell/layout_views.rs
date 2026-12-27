//! Plugin views in terminal cells: lists and trees as rows, buttons as a
//! row of boxes, markdown as text, and pictures as their text frames or,
//! without those, as the list of their hotspots.

use std::collections::{HashMap, HashSet};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::api::schema::{
    PluginViewContent, PluginViewHotspot, PluginViewItem, PluginViewSnapshot, PluginViewTone,
};
use crate::app::state::Palette;

use super::render::{display_width, put_text};

/// One place a press in a plugin view lands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ViewHit {
    pub(super) rect: Rect,
    pub(super) view: String,
    pub(super) target: ViewTarget,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ViewTarget {
    /// An item or a hotspot; `index` counts the rows a key moves over.
    Item { id: String, index: usize },
    /// The fold mark of a tree item with children.
    Fold(String),
    /// A board column, under its cards: a drop there lands last in it.
    Column(String),
    /// A ‹ or › mark that shows a board from this column on.
    FirstColumn(usize),
    /// As [`ViewTarget::Column`], on a board whose columns are stacked: the
    /// wheel there scrolls the whole board, now drawn from the block `from`.
    StackedColumn { id: String, from: usize },
    /// A ↑ or ↓ mark that shows a stacked board from this place on.
    StackScroll(usize),
}

/// What the user changed in a view that the server does not keep.
#[derive(Debug, Default)]
pub(super) struct ViewUi {
    /// Rows, or blocks on a board whose columns are stacked.
    pub(super) scroll: usize,
    /// Tree items the user opened or folded, against the item's own default.
    pub(super) toggled: HashSet<String>,
    /// The item keys move over, by row index.
    pub(super) highlighted: Option<usize>,
    /// Keys moved the highlight, so the next frame scrolls it into view.
    /// Why not every frame: the wheel must be free to leave it.
    pub(super) reveal: bool,
    /// The first board column shown when not all fit.
    pub(super) first_column: usize,
    /// Cards scrolled past at the top of each board column, by column id.
    pub(super) column_scroll: HashMap<String, usize>,
    /// Cells at the end of an agent's one-row card kept for its mark.
    pub(super) mark_room: super::assumptions::MarkRoom,
}

/// The rows a view draws: its items flattened in tree order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row<'a> {
    pub(super) id: String,
    pub(super) depth: u16,
    pub(super) section: Option<String>,
    /// The item drawn. Why borrowed: a clone would copy every descendant
    /// once per ancestor, each frame.
    pub(super) item: std::borrow::Cow<'a, PluginViewItem>,
    /// `Some(open)` when it has children.
    pub(super) fold: Option<bool>,
}

/// The rows of `items`, children under open parents only.
pub(super) fn rows<'a>(
    items: &'a [PluginViewItem],
    tree: bool,
    toggled: &HashSet<String>,
) -> Vec<Row<'a>> {
    fn walk<'a>(
        items: &'a [PluginViewItem],
        depth: u16,
        tree: bool,
        toggled: &HashSet<String>,
        out: &mut Vec<Row<'a>>,
    ) {
        for item in items {
            let has_children = tree && !item.children.is_empty();
            let open =
                has_children && (item.collapsed.unwrap_or(false) == toggled.contains(&item.id));
            out.push(Row {
                id: item.id.clone(),
                depth,
                section: item.section.clone(),
                item: std::borrow::Cow::Borrowed(item),
                fold: has_children.then_some(open),
            });
            if open {
                walk(&item.children, depth + 1, tree, toggled, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(items, 0, tree, toggled, &mut out);
    out
}

fn hotspot_rows(hotspots: &[PluginViewHotspot]) -> Vec<Row<'static>> {
    hotspots
        .iter()
        .map(|spot| Row {
            id: spot.id.clone(),
            depth: 0,
            section: None,
            item: std::borrow::Cow::Owned(PluginViewItem {
                id: spot.id.clone(),
                label: if spot.label.is_empty() {
                    spot.id.clone()
                } else {
                    spot.label.clone()
                },
                ..PluginViewItem::default()
            }),
            fold: None,
        })
        .collect()
}

/// The rows keys move over in a view: its items, buttons or hotspots.
pub(super) fn choosable_rows<'a>(content: &'a PluginViewContent, ui: &ViewUi) -> Vec<Row<'a>> {
    match content {
        PluginViewContent::List { items } | PluginViewContent::Buttons { items } => {
            rows(items, false, &ui.toggled)
        }
        PluginViewContent::Tree { items } => rows(items, true, &ui.toggled),
        PluginViewContent::Image { hotspots, .. } => hotspot_rows(hotspots),
        PluginViewContent::Board { columns } => super::layout_board::board_rows(columns),
        PluginViewContent::Markdown { .. } | PluginViewContent::Unknown => Vec::new(),
    }
}

pub(super) fn tone_color(tone: Option<PluginViewTone>, palette: &Palette) -> Color {
    match tone {
        Some(PluginViewTone::Ok) => palette.green,
        Some(PluginViewTone::Warn) => palette.yellow,
        Some(PluginViewTone::Bad) => palette.red,
        Some(PluginViewTone::Dim) => palette.overlay0,
        _ => palette.overlay1,
    }
}

fn hex_color(text: &str) -> Option<Color> {
    let hex = text.strip_prefix('#')?;
    let value = u32::from_str_radix(hex, 16)
        .ok()
        .filter(|_| hex.len() == 6)?;
    Some(Color::Rgb(
        (value >> 16) as u8,
        (value >> 8) as u8,
        value as u8,
    ))
}

pub(super) struct ViewDraw<'a> {
    pub(super) name: &'a str,
    pub(super) held: Option<&'a PluginViewSnapshot>,
    /// The server answers `plugin.view.read`.
    pub(super) advertised: bool,
    /// Milliseconds since the client started, to turn picture frames.
    pub(super) clock_ms: u128,
    pub(super) palette: &'a Palette,
    /// The slot's `compact` option: a board draws one-row cards.
    pub(super) compact: bool,
    /// The slot's `vertical` option: a board stacks its columns.
    pub(super) vertical: Option<bool>,
}

/// Draws one view into `area` and records its presses.
pub(super) fn render_view(
    buffer: &mut Buffer,
    area: Rect,
    draw: ViewDraw<'_>,
    ui: &mut ViewUi,
    hits: &mut Vec<ViewHit>,
) {
    let area = area.intersection(buffer.area);
    if area.is_empty() {
        return;
    }
    let palette = draw.palette;
    let muted = Style::default().fg(palette.overlay0);
    let Some(held) = draw.held else {
        let text = if draw.advertised {
            "…"
        } else {
            "this server has no plugin views"
        };
        put_text(buffer, area.x, area.y, area.width, text, muted);
        return;
    };
    let mut body = area;
    if let Some(error) = held.error.as_deref() {
        put_text(
            buffer,
            area.x,
            area.y,
            area.width,
            error.lines().next().unwrap_or(error),
            Style::default().fg(palette.red),
        );
        body = Rect::new(
            area.x,
            area.y + 1,
            area.width,
            area.height.saturating_sub(1),
        );
    }
    let Some(content) = held.content.as_ref() else {
        return;
    };
    match content {
        PluginViewContent::List { items } => {
            let rows = rows(items, false, &ui.toggled);
            render_rows(buffer, body, draw.name, &rows, false, ui, palette, hits);
        }
        PluginViewContent::Tree { items } => {
            let rows = rows(items, true, &ui.toggled);
            render_rows(buffer, body, draw.name, &rows, true, ui, palette, hits);
        }
        PluginViewContent::Buttons { items } => {
            render_buttons(buffer, body, draw.name, items, ui, palette, hits);
        }
        PluginViewContent::Markdown { text } => render_markdown(buffer, body, text, ui, palette),
        PluginViewContent::Board { columns } => {
            super::layout_board::render_board(
                buffer,
                body,
                draw.name,
                columns,
                draw.compact,
                draw.vertical,
                ui,
                palette,
                hits,
            );
        }
        PluginViewContent::Image {
            frames,
            frame_ms,
            hotspots,
            ..
        } => {
            let texts: Vec<&str> = frames
                .iter()
                .filter_map(|frame| frame.text.as_deref())
                .collect();
            if texts.is_empty() {
                // Why the hotspots as a list: they are what a picture lets
                // the user choose, and a terminal cannot show the picture.
                let rows = hotspot_rows(hotspots);
                render_rows(buffer, body, draw.name, &rows, false, ui, palette, hits);
            } else {
                let index = frame_index(texts.len(), *frame_ms, draw.clock_ms);
                for (offset, line) in texts[index]
                    .lines()
                    .take(usize::from(body.height))
                    .enumerate()
                {
                    put_text(
                        buffer,
                        body.x,
                        body.y + offset as u16,
                        body.width,
                        line,
                        Style::default().fg(palette.text),
                    );
                }
                // Why the text's own box: hotspots are shares of the
                // picture, and the text is the picture here.
                let text = texts[index];
                let picture = Rect::new(
                    body.x,
                    body.y,
                    text.lines()
                        .map(unicode_width::UnicodeWidthStr::width)
                        .max()
                        .unwrap_or(0)
                        .min(usize::from(body.width)) as u16,
                    text.lines().count().min(usize::from(body.height)) as u16,
                );
                hotspot_hits(picture, draw.name, hotspots, hits);
            }
        }
        PluginViewContent::Unknown => {
            put_text(
                buffer,
                body.x,
                body.y,
                body.width,
                "this view needs a newer herdr",
                muted,
            );
        }
    }
}

/// Lays each hotspot over the text picture by its share of it.
fn hotspot_hits(
    body: Rect,
    view: &str,
    hotspots: &[crate::api::schema::PluginViewHotspot],
    hits: &mut Vec<ViewHit>,
) {
    let scale =
        |share: f32, length: u16| (share.clamp(0.0, 1.0) * f32::from(length)).round() as u16;
    for (index, spot) in hotspots.iter().enumerate() {
        let x = scale(spot.x, body.width);
        let y = scale(spot.y, body.height);
        let rect = Rect::new(
            body.x + x,
            body.y + y,
            scale(spot.w, body.width).max(1),
            scale(spot.h, body.height).max(1),
        )
        .intersection(body);
        if rect.is_empty() {
            continue;
        }
        hits.push(ViewHit {
            rect,
            view: view.to_string(),
            target: ViewTarget::Item {
                id: spot.id.clone(),
                index,
            },
        });
    }
}

/// The frame shown at `clock_ms`; the first when frames do not turn.
pub(super) fn frame_index(count: usize, frame_ms: Option<u32>, clock_ms: u128) -> usize {
    match frame_ms.filter(|ms| *ms > 0) {
        Some(ms) if count > 1 => (clock_ms / u128::from(ms) % count as u128) as usize,
        _ => 0,
    }
}

fn render_rows(
    buffer: &mut Buffer,
    area: Rect,
    view: &str,
    rows: &[Row],
    tree: bool,
    ui: &mut ViewUi,
    palette: &Palette,
    hits: &mut Vec<ViewHit>,
) {
    // Lines: a section heading where the section changes, then the item.
    let mut lines: Vec<(Option<usize>, Option<&str>)> = Vec::new();
    let mut section: Option<&str> = None;
    for (index, row) in rows.iter().enumerate() {
        if row.section.as_deref() != section && row.section.is_some() {
            lines.push((None, row.section.as_deref()));
        }
        section = row.section.as_deref();
        lines.push((Some(index), None));
    }
    let height = usize::from(area.height);
    let max_scroll = lines.len().saturating_sub(height);
    // Why the highlight pulls the window: keys must not move off screen.
    if let Some(line) = std::mem::take(&mut ui.reveal)
        .then_some(ui.highlighted)
        .flatten()
        .and_then(|index| lines.iter().position(|(row, _)| *row == Some(index)))
    {
        if line < ui.scroll {
            ui.scroll = line;
        } else if line >= ui.scroll + height {
            ui.scroll = line + 1 - height;
        }
    }
    ui.scroll = ui.scroll.min(max_scroll);
    for (offset, (row, heading)) in lines.iter().skip(ui.scroll).take(height).enumerate() {
        let y = area.y + offset as u16;
        let line = Rect::new(area.x, y, area.width, 1);
        if let Some(heading) = heading {
            put_text(
                buffer,
                line.x,
                y,
                line.width,
                &format!(" {heading}"),
                Style::default()
                    .fg(palette.overlay0)
                    .add_modifier(Modifier::BOLD),
            );
            continue;
        }
        let Some(index) = *row else { continue };
        let row = &rows[index];
        let highlighted = ui.highlighted == Some(index);
        let base = if highlighted {
            Style::default().bg(palette.active_row_bg)
        } else {
            Style::default()
        };
        if highlighted {
            buffer.set_style(line, base);
        }
        let mut x = line
            .x
            .saturating_add(1)
            .saturating_add(row.depth.saturating_mul(2));
        if let Some(open) = row.fold {
            // Why the check: a deep indent in a narrow slot puts the mark
            // past the row, over whatever lies beside it.
            if x < line.right() {
                let mark = if open { "▾" } else { "▸" };
                put_text(buffer, x, y, 1, mark, base.fg(palette.overlay0));
                hits.push(ViewHit {
                    rect: Rect::new(x, y, 1, 1),
                    view: view.to_string(),
                    target: ViewTarget::Fold(row.id.clone()),
                });
            }
            x = x.saturating_add(2);
        } else if tree {
            // Why a blank mark: leaves line up with their open siblings.
            x += 2;
        }
        if let Some(icon) = row.item.icon.as_deref() {
            let color = row
                .item
                .color
                .as_deref()
                .and_then(hex_color)
                .unwrap_or(palette.accent);
            put_text(
                buffer,
                x,
                y,
                line.right().saturating_sub(x),
                icon,
                base.fg(color),
            );
            x = x.saturating_add(display_width(icon) + 1);
        }
        let mut badges: Vec<(&str, Option<PluginViewTone>)> = Vec::new();
        if let Some(badge) = row.item.badge.as_deref() {
            badges.push((badge, row.item.tone));
        }
        badges.extend(
            row.item
                .badges
                .iter()
                .map(|badge| (badge.text.as_str(), badge.tone)),
        );
        let mut right = line.right();
        for (text, tone) in badges.iter().rev() {
            let width = display_width(text);
            if right < x + width + 2 {
                break;
            }
            right -= width + 1;
            put_text(
                buffer,
                right,
                y,
                width,
                text,
                base.fg(tone_color(*tone, palette)),
            );
        }
        let room = right.saturating_sub(x).saturating_sub(1);
        put_text(buffer, x, y, room, &row.item.label, base.fg(palette.text));
        if let Some(detail) = row.item.detail.as_deref() {
            let after = x.saturating_add(display_width(&row.item.label) + 1);
            if after < x + room {
                put_text(
                    buffer,
                    after,
                    y,
                    (x + room).saturating_sub(after),
                    detail,
                    base.fg(palette.overlay0),
                );
            }
        }
        hits.push(ViewHit {
            rect: line,
            view: view.to_string(),
            target: ViewTarget::Item {
                id: row.id.clone(),
                index,
            },
        });
    }
}

fn render_buttons(
    buffer: &mut Buffer,
    area: Rect,
    view: &str,
    items: &[PluginViewItem],
    ui: &ViewUi,
    palette: &Palette,
    hits: &mut Vec<ViewHit>,
) {
    let (mut x, mut y) = (area.x, area.y);
    for (index, item) in items.iter().enumerate() {
        let label = match item.icon.as_deref() {
            Some(icon) => format!(" {icon} {} ", item.label),
            None => format!(" {} ", item.label),
        };
        let width = display_width(&label).min(area.width);
        if x > area.x && x + width > area.right() {
            x = area.x;
            y += 1;
        }
        if y >= area.bottom() {
            break;
        }
        let style = if ui.highlighted == Some(index) {
            Style::default()
                .fg(palette.text)
                .bg(palette.active_row_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.text).bg(palette.surface0)
        };
        put_text(buffer, x, y, width, &label, style);
        hits.push(ViewHit {
            rect: Rect::new(x, y, width, 1),
            view: view.to_string(),
            target: ViewTarget::Item {
                id: item.id.clone(),
                index,
            },
        });
        x = x.saturating_add(width + 1);
    }
}

/// Markdown as plain lines: headings bold, markers dropped, long lines cut.
fn render_markdown(
    buffer: &mut Buffer,
    area: Rect,
    text: &str,
    ui: &mut ViewUi,
    palette: &Palette,
) {
    let lines: Vec<&str> = text.lines().collect();
    ui.scroll = ui
        .scroll
        .min(lines.len().saturating_sub(usize::from(area.height)));
    for (offset, line) in lines
        .iter()
        .skip(ui.scroll)
        .take(usize::from(area.height))
        .enumerate()
    {
        let trimmed = line.trim_start_matches('#');
        let heading = trimmed.len() != line.len();
        let shown = trimmed.trim_start().replace("**", "").replace('`', "");
        let style = if heading {
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.subtext0)
        };
        put_text(
            buffer,
            area.x + 1,
            area.y + offset as u16,
            area.width.saturating_sub(1),
            &shown,
            style,
        );
    }
}

/// Per-view state the client keeps, by `<plugin.id>.<view.id>`.
pub(super) type ViewUis = HashMap<String, ViewUi>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{PluginViewFrame, PluginViewState};

    fn item(id: &str, children: Vec<PluginViewItem>) -> PluginViewItem {
        PluginViewItem {
            id: id.into(),
            label: id.to_uppercase(),
            children,
            ..PluginViewItem::default()
        }
    }

    fn snapshot(content: PluginViewContent) -> PluginViewSnapshot {
        PluginViewSnapshot {
            view: "p.v".into(),
            title: "V".into(),
            kind: Default::default(),
            revision: 1,
            state: PluginViewState::Ready,
            content: Some(content),
            error: None,
            refreshed_unix_ms: None,
            selectable: true,
            menu: Vec::new(),
            movable: false,
        }
    }

    fn draw(
        content: PluginViewContent,
        width: u16,
        height: u16,
        ui: &mut ViewUi,
    ) -> (Vec<String>, Vec<ViewHit>) {
        let held = snapshot(content);
        let palette = Palette::catppuccin();
        let mut buffer = Buffer::empty(Rect::new(0, 0, width, height));
        let mut hits = Vec::new();
        let area = buffer.area;
        render_view(
            &mut buffer,
            area,
            ViewDraw {
                name: "p.v",
                held: Some(&held),
                advertised: true,
                clock_ms: 0,
                palette: &palette,
                compact: false,
                vertical: None,
            },
            ui,
            &mut hits,
        );
        let lines = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect();
        (lines, hits)
    }

    #[test]
    fn a_tree_shows_open_children_and_folds_by_the_users_toggle() {
        let items = vec![item("a", vec![item("a1", vec![])]), item("b", vec![])];
        let mut ui = ViewUi::default();
        let (lines, hits) = draw(
            PluginViewContent::Tree {
                items: items.clone(),
            },
            12,
            4,
            &mut ui,
        );
        assert_eq!(lines, vec![" ▾ A", "     A1", "   B", ""]);
        assert_eq!(hits[0].target, ViewTarget::Fold("a".into()));
        ui.toggled.insert("a".into());
        let (lines, _) = draw(PluginViewContent::Tree { items }, 12, 4, &mut ui);
        assert_eq!(lines, vec![" ▸ A", "   B", "", ""]);
    }

    #[test]
    fn sections_head_their_items_and_badges_sit_right() {
        let mut first = item("a", vec![]);
        first.section = Some("Open".into());
        first.badge = Some("3".into());
        let mut second = item("b", vec![]);
        second.section = Some("Open".into());
        let mut ui = ViewUi::default();
        let (lines, hits) = draw(
            PluginViewContent::List {
                items: vec![first, second],
            },
            10,
            3,
            &mut ui,
        );
        assert_eq!(lines, vec![" Open", " A      3", " B"]);
        assert_eq!(
            hits.iter().map(|hit| hit.rect.y).collect::<Vec<_>>(),
            vec![1, 2]
        );
    }

    #[test]
    fn a_highlight_keys_moved_pulls_the_window_to_it_and_one_clicked_does_not() {
        let items: Vec<_> = (0..10).map(|n| item(&format!("i{n}"), vec![])).collect();
        let mut ui = ViewUi {
            highlighted: Some(7),
            reveal: true,
            ..ViewUi::default()
        };
        let content = PluginViewContent::List { items };
        let (lines, _) = draw(content.clone(), 8, 3, &mut ui);
        assert_eq!(lines, vec![" I5", " I6", " I7"]);
        ui.scroll = 0;
        let (lines, _) = draw(content, 8, 3, &mut ui);
        assert_eq!(lines, vec![" I0", " I1", " I2"]);
    }

    #[test]
    fn a_picture_shows_its_text_frame_in_turn_or_else_its_hotspots() {
        let frames = vec![
            PluginViewFrame {
                text: Some("><>".into()),
                ..PluginViewFrame::default()
            },
            PluginViewFrame {
                text: Some(" ><>".into()),
                ..PluginViewFrame::default()
            },
        ];
        assert_eq!(frame_index(2, Some(500), 0), 0);
        assert_eq!(frame_index(2, Some(500), 600), 1);
        assert_eq!(frame_index(2, None, 600), 0);
        let mut ui = ViewUi::default();
        let (lines, _) = draw(
            PluginViewContent::Image {
                frames,
                frame_ms: None,
                fit: Default::default(),
                hotspots: Vec::new(),
            },
            6,
            1,
            &mut ui,
        );
        assert_eq!(lines, vec!["><>"]);
        let fish = PluginViewHotspot {
            id: "fish".into(),
            label: "Fish".into(),
            x: 0.5,
            y: 0.,
            w: 0.25,
            h: 1.,
        };
        let (_, hits) = draw(
            PluginViewContent::Image {
                frames: vec![PluginViewFrame {
                    text: Some("tank\ntank".into()),
                    ..PluginViewFrame::default()
                }],
                frame_ms: None,
                fit: Default::default(),
                hotspots: vec![fish],
            },
            12,
            3,
            &mut ui,
        );
        assert_eq!(
            hits.iter().map(|hit| hit.rect).collect::<Vec<_>>(),
            vec![Rect::new(2, 0, 1, 2)],
            "a hotspot keeps its place over the text picture"
        );
        let (lines, hits) = draw(
            PluginViewContent::Image {
                frames: vec![PluginViewFrame::default()],
                frame_ms: None,
                fit: Default::default(),
                hotspots: vec![PluginViewHotspot {
                    id: "fish".into(),
                    label: "Fish".into(),
                    x: 0.,
                    y: 0.,
                    w: 1.,
                    h: 1.,
                }],
            },
            8,
            1,
            &mut ui,
        );
        assert_eq!(lines, vec![" Fish"]);
        assert_eq!(
            hits[0].target,
            ViewTarget::Item {
                id: "fish".into(),
                index: 0
            }
        );
    }

    #[test]
    fn buttons_flow_in_a_row_and_wrap() {
        let items = vec![item("go", vec![]), item("stop", vec![]), item("x", vec![])];
        let mut ui = ViewUi::default();
        let (lines, hits) = draw(PluginViewContent::Buttons { items }, 12, 2, &mut ui);
        assert_eq!(lines, vec![" GO   STOP", " X"]);
        assert_eq!(hits.len(), 3);
    }
}
