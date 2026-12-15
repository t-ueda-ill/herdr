use super::*;

/// One row of a filterable list picker.
pub(super) struct PickerRow<'a> {
    pub(super) title: &'a str,
    pub(super) status: &'a str,
    pub(super) detail: &'a str,
    /// Drawn only when the picker has a favorites column.
    pub(super) favorite: bool,
    /// An unstarred row that stays listed so `*` can restore it; drawn ☆.
    pub(super) unstarred: bool,
}

/// A filterable list modal: title, `/` filter, two-line rows, open/cancel
/// buttons. Why not one renderer per picker: open worktree and open ssh host
/// must look and click the same way.
pub(super) struct ListPicker<'a> {
    pub(super) title: &'a str,
    pub(super) filter_hint: &'a str,
    pub(super) count_noun: &'a str,
    pub(super) empty_message: &'a str,
    pub(super) total: usize,
    /// `(shown, total)` for the count label when some rows are not the
    /// noun. Why not derive it from `total`: that also sizes the popup, which
    /// must still fit every row.
    pub(super) counted: Option<(usize, usize)>,
    pub(super) filtered: Vec<usize>,
    pub(super) selected: usize,
    pub(super) query: &'a TextEditor,
    pub(super) search_focused: bool,
    pub(super) opening: bool,
    pub(super) error: Option<&'a str>,
    /// Adds a ★ column on every row and a favorite button. Why not on every
    /// picker: only the open pickers remember favorites.
    pub(super) favorites: bool,
    /// A button between open and cancel for an action on the selected row,
    /// such as `" del stop "`. Ignored when `favorites` takes that place.
    pub(super) action: Option<&'a str>,
    /// Rows of one line, with no detail. Why not for every picker: the
    /// open pickers show a path or a state under each name.
    pub(super) single_line: bool,
}

/// Cells of the ★ column, counted from the row's left edge. The cell after
/// the star still opens the row, so a slightly missed click is not a toggle.
const FAVORITE_COLUMN_WIDTH: u16 = 2;

pub(super) fn render_list_picker_overlay<'a>(
    b: &mut Buffer,
    picker: &ListPicker<'_>,
    picker_row: impl Fn(usize) -> PickerRow<'a>,
    p: &Palette,
) -> Option<OverlayRender> {
    // Two rows of border and six of title, search, rule and buttons around
    // the two-line rows: anything less hides the last row.
    let row_height: u16 = if picker.single_line { 1 } else { 2 };
    let popup_height = (picker.total.saturating_mul(row_height as usize) + 8).clamp(12, 26) as u16;
    let popup = popup(b.area, 96, popup_height)?;
    let inner = panel(b, popup, p.accent, p.panel_bg)?;
    put_text(
        b,
        inner.x,
        inner.y,
        inner.width,
        picker.title,
        Style::default()
            .fg(p.text)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    let search = Rect::new(inner.x, inner.y + 1, inner.width, 1);
    let filtered = &picker.filtered;
    put_text(
        b,
        search.x,
        search.y,
        search.width,
        &if picker.search_focused {
            " / ".to_owned()
        } else if !picker.query.is_empty() {
            format!(" / {}", picker.query)
        } else {
            format!(" / {}", picker.filter_hint)
        },
        Style::default()
            .fg(if picker.search_focused {
                p.text
            } else {
                p.overlay0
            })
            .bg(p.panel_bg),
    );
    let (shown, counted_total) = picker.counted.unwrap_or((filtered.len(), picker.total));
    let count = if shown == counted_total {
        format!("{counted_total} {}", picker.count_noun)
    } else {
        format!("{shown}/{counted_total} {}", picker.count_noun)
    };
    let cursor = if picker.search_focused {
        text_editor::render(
            b,
            Rect::new(
                search.x + 3,
                search.y,
                search.width.saturating_sub(4 + display_width(&count)),
                1,
            ),
            picker.query,
            Style::default().fg(p.text).bg(p.panel_bg),
        )
    } else {
        None
    };
    put_right_text(
        b,
        search,
        search.y,
        &count,
        Style::default().fg(p.overlay0).bg(p.panel_bg),
    );
    put_text(
        b,
        inner.x,
        inner.y + 2,
        inner.width,
        &"─".repeat(inner.width as usize),
        Style::default().fg(p.surface1).bg(p.panel_bg),
    );
    let body = Rect::new(
        inner.x,
        inner.y + 3,
        inner.width,
        inner.height.saturating_sub(6),
    );
    let visible_count = (body.height / row_height).max(1) as usize;
    let selected_position = filtered
        .iter()
        .position(|index| *index == picker.selected)
        .unwrap_or(0);
    let start = selected_position
        .saturating_sub(visible_count.saturating_sub(1))
        .min(filtered.len().saturating_sub(visible_count));
    let mut row_hits = Vec::new();
    let mut favorite_marks = Vec::new();
    for (visible, entry_index) in filtered
        .iter()
        .copied()
        .skip(start)
        .take(visible_count)
        .enumerate()
    {
        let entry = picker_row(entry_index);
        let rect = Rect::new(
            body.x,
            body.y + visible as u16 * row_height,
            body.width,
            row_height,
        );
        row_hits.push((rect, entry_index));
        // Every row reserves the column, so non-favorites have a target and
        // titles stay aligned whether starred or not.
        let (title_mark, detail_mark) = match (picker.favorites, entry.favorite, entry.unstarred) {
            (false, _, _) => ("", ""),
            (true, true, _) => ("★ ", "  "),
            (true, false, true) => ("☆ ", "  "),
            (true, false, false) => ("  ", "  "),
        };
        if picker.favorites {
            favorite_marks.push((
                Rect::new(
                    rect.x,
                    rect.y,
                    FAVORITE_COLUMN_WIDTH.min(rect.width),
                    rect.height,
                ),
                entry_index,
            ));
        }
        let selected = entry_index == picker.selected;
        let style = if selected {
            Style::default().fg(p.accent_foreground()).bg(p.accent)
        } else {
            Style::default().fg(p.text).bg(p.panel_bg)
        };
        b.set_style(rect, style);
        put_text(
            b,
            rect.x,
            rect.y,
            rect.width,
            &format!(" {title_mark}{}", entry.title),
            style.add_modifier(Modifier::BOLD),
        );
        if !entry.status.is_empty() {
            put_right_text(b, rect, rect.y, entry.status, style);
        }
        if !picker.single_line {
            put_text(
                b,
                rect.x,
                rect.y + 1,
                rect.width,
                &format!(" {detail_mark}{}", entry.detail),
                if selected {
                    style
                } else {
                    Style::default().fg(p.overlay0).bg(p.panel_bg)
                },
            );
        }
    }
    if filtered.is_empty() {
        put_text(
            b,
            body.x,
            body.y,
            body.width,
            picker.empty_message,
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    if picker.opening {
        put_text(
            b,
            inner.x,
            inner.bottom() - 3,
            inner.width,
            " opening…",
            Style::default().fg(p.accent).bg(p.panel_bg),
        );
    } else if let Some(error) = picker.error {
        put_text(
            b,
            inner.x,
            inner.bottom() - 3,
            inner.width,
            &format!(" {error}"),
            Style::default().fg(p.red).bg(p.panel_bg),
        );
    }
    let button_row = inner.height.saturating_sub(1);
    let action = picker.action.filter(|_| !picker.favorites);
    let (primary, favorite, cancel) = if picker.favorites || action.is_some() {
        let middle = action.map_or(12, display_width);
        let buttons = row(inner, &[10, middle, 12], 2, button_row);
        let [primary, favorite, cancel] = buttons.as_slice() else {
            return None;
        };
        (*primary, *favorite, *cancel)
    } else {
        let buttons = row(inner, &[10, 12], 2, button_row);
        let [primary, cancel] = buttons.as_slice() else {
            return None;
        };
        (*primary, Rect::default(), *cancel)
    };
    let secondary = Style::default()
        .fg(p.text)
        .bg(p.surface0)
        .add_modifier(Modifier::BOLD);
    button(
        b,
        primary,
        " ↵ open ",
        Style::default()
            .fg(p.accent_foreground())
            .bg(p.accent)
            .add_modifier(Modifier::BOLD),
    );
    if picker.favorites {
        button(b, favorite, " * favorite ", secondary);
    }
    if let Some(label) = action {
        button(b, favorite, label, secondary);
    }
    button(b, cancel, " esc cancel ", secondary);
    Some(OverlayRender {
        area: popup,
        primary,
        clear: Rect::default(),
        cancel,
        navigator_popup: Rect::default(),
        navigator_search: Rect::default(),
        navigator_rows: Vec::new(),
        worktree_search: search,
        worktree_rows: row_hits,
        favorite: if picker.favorites {
            favorite
        } else {
            Rect::default()
        },
        secondary: if action.is_some() {
            favorite
        } else {
            Rect::default()
        },
        favorite_marks,
        cursor: cursor.filter(|_| !picker.opening),
        ..OverlayRender::default()
    })
}
