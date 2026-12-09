//! The clipboard memo's text: several lines, a cursor, and the soft-wrapped
//! rows the popup draws. Pure state, so every edit is testable without a
//! terminal.

use std::borrow::Cow;

use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// The most text the memo holds. Why a limit: every frame wraps the whole
/// memo, and a pasted log of many megabytes would stall the client.
pub(super) const MEMO_MAX_BYTES: usize = 256 * 1024;

/// The cells a tab takes. Why fixed, not to the next stop: rows wrap, so a
/// stop column would move with the popup's width.
const TAB_CELLS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MemoTooLarge;

/// What a key did to the memo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MemoKey {
    /// Not a memo key: the popup may use it.
    Ignored,
    /// The text, the cursor or the scroll changed.
    Handled,
    /// The key would make the memo larger than [`MEMO_MAX_BYTES`].
    TooLarge,
}

/// One drawn row: a byte range of the memo, without its line break.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MemoRow {
    pub start: usize,
    pub end: usize,
    /// The row ends its line, so a cursor at `end` sits on this row.
    pub line_end: bool,
}

/// One frame of the memo: its rows, the first one drawn, and the cursor's
/// row and column.
pub(super) struct MemoView<'a> {
    pub rows: Cow<'a, [MemoRow]>,
    pub scroll: usize,
    pub cursor: (usize, usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MemoEditor {
    text: String,
    cursor: usize,
    /// The column Up and Down keep while they cross shorter rows.
    goal: Option<usize>,
    /// The first drawn row the reader last chose.
    scroll: usize,
    /// Draw the rows around the cursor. Cleared by the wheel, so the reader
    /// can scroll away from the cursor.
    follow: bool,
    /// The rows last drawn and their width. Why kept: pane output repaints
    /// the frame under the popup, and the text has not changed.
    wrapped: Option<(u16, Vec<MemoRow>)>,
}

impl Default for MemoEditor {
    fn default() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            goal: None,
            scroll: 0,
            follow: true,
            wrapped: None,
        }
    }
}

/// The cells a grapheme takes on screen. Why not `width()` alone: the
/// frame encoder draws a half-width kana with a voiced mark in two cells.
pub(super) fn grapheme_cells(grapheme: &str) -> usize {
    if grapheme == "\t" {
        TAB_CELLS
    } else if crate::protocol::render_ansi::is_halfwidth_katakana_voiced_grapheme(grapheme) {
        2
    } else {
        grapheme.width()
    }
}

/// Line breaks become `\n`; tabs stay; other control characters go. Why
/// drop them: an escape byte in the memo would be drawn as a raw control.
fn normalize(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                normalized.push('\n');
            }
            '\n' | '\t' => normalized.push(ch),
            ch if !ch.is_control() => normalized.push(ch),
            _ => {}
        }
    }
    normalized
}

impl MemoEditor {
    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn line_count(&self) -> usize {
        self.text.split('\n').count()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn insert_text(&mut self, text: &str) -> Result<bool, MemoTooLarge> {
        let normalized = normalize(text);
        if normalized.is_empty() {
            return Ok(false);
        }
        // Why refuse rather than cut: a cut paste looks complete and is not.
        if self.text.len() + normalized.len() > MEMO_MAX_BYTES {
            return Err(MemoTooLarge);
        }
        self.text.insert_str(self.cursor, &normalized);
        self.wrapped = None;
        self.cursor += normalized.len();
        self.repair_cursor();
        self.moved();
        Ok(true)
    }

    fn moved(&mut self) {
        self.goal = None;
        self.follow = true;
    }

    fn repair_cursor(&mut self) {
        // Why snap forward: an edit can join clusters across the cursor.
        self.cursor = self
            .text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .find(|index| *index >= self.cursor)
            .unwrap_or(self.text.len());
    }

    fn previous(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn next(&self) -> usize {
        self.cursor
            + self.text[self.cursor..]
                .graphemes(true)
                .next()
                .map_or(0, str::len)
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |index| self.cursor + index)
    }

    fn remove(&mut self, start: usize, end: usize) {
        if start < end {
            self.text.replace_range(start..end, "");
            self.wrapped = None;
            self.cursor = start;
            self.repair_cursor();
        }
        self.moved();
    }

    /// The memo cut into rows of at most `width` cells. An empty line is one
    /// empty row; a grapheme wider than the row gets a row of its own.
    pub fn rows(&self, width: u16) -> Cow<'_, [MemoRow]> {
        match &self.wrapped {
            Some((wrapped_width, rows)) if *wrapped_width == width => Cow::Borrowed(rows),
            _ => Cow::Owned(self.wrap(width)),
        }
    }

    /// Keeps the rows of `width` for the next frames. Why after drawing:
    /// drawing reads the memo only.
    pub fn keep_rows(&mut self, width: u16) {
        if !matches!(&self.wrapped, Some((wrapped_width, _)) if *wrapped_width == width) {
            self.wrapped = Some((width, self.wrap(width)));
        }
    }

    fn wrap(&self, width: u16) -> Vec<MemoRow> {
        let width = usize::from(width.max(1));
        let mut rows = Vec::new();
        let mut line_start = 0;
        for line in self.text.split('\n') {
            let mut start = line_start;
            let mut cells = 0;
            for (offset, grapheme) in line.grapheme_indices(true) {
                let index = line_start + offset;
                let grapheme_width = grapheme_cells(grapheme);
                if cells > 0 && cells + grapheme_width > width {
                    rows.push(MemoRow {
                        start,
                        end: index,
                        line_end: false,
                    });
                    start = index;
                    cells = 0;
                }
                cells += grapheme_width;
            }
            rows.push(MemoRow {
                start,
                end: line_start + line.len(),
                line_end: true,
            });
            line_start += line.len() + 1;
        }
        rows
    }

    fn row_of(rows: &[MemoRow], cursor: usize) -> usize {
        rows.iter()
            .position(|row| {
                row.start <= cursor && (cursor < row.end || cursor == row.end && row.line_end)
            })
            .unwrap_or(rows.len().saturating_sub(1))
    }

    fn column_in(&self, row: MemoRow, cursor: usize) -> usize {
        self.text[row.start..cursor.clamp(row.start, row.end)]
            .graphemes(true)
            .map(grapheme_cells)
            .sum()
    }

    /// The byte offset in `row` nearest to `column` cells, never past it.
    fn offset_at(&self, row: MemoRow, column: usize) -> usize {
        let mut cells = 0;
        for (offset, grapheme) in self.text[row.start..row.end].grapheme_indices(true) {
            let next = cells + grapheme_cells(grapheme);
            if next > column {
                return row.start + offset;
            }
            cells = next;
        }
        // Why not `row.end` on a wrapped row: that offset draws on the next row.
        if row.line_end {
            row.end
        } else {
            self.text[row.start..row.end]
                .grapheme_indices(true)
                .next_back()
                .map_or(row.start, |(offset, _)| row.start + offset)
        }
    }

    /// The cursor's row and column among `rows(width)`.
    #[cfg(test)]
    pub fn cursor_cell(&self, width: u16) -> (usize, usize) {
        let rows = self.rows(width);
        let row = Self::row_of(&rows, self.cursor);
        (row, self.column_in(rows[row], self.cursor))
    }

    fn move_rows(&mut self, delta: isize, width: u16) {
        let rows = self.rows(width);
        let row = Self::row_of(&rows, self.cursor);
        let goal = self
            .goal
            .unwrap_or_else(|| self.column_in(rows[row], self.cursor));
        let target = row
            .saturating_add_signed(delta)
            .min(rows.len().saturating_sub(1));
        self.cursor = if delta < 0 && row == 0 {
            0
        } else if delta > 0 && row + 1 == rows.len() {
            self.text.len()
        } else {
            self.offset_at(rows[target], goal)
        };
        self.goal = Some(goal);
        self.follow = true;
    }

    /// Puts the cursor at a drawn cell, as a click does.
    pub fn place_cursor(&mut self, row: usize, column: usize, width: u16) {
        let rows = self.rows(width);
        let row = rows[row.min(rows.len().saturating_sub(1))];
        self.cursor = self.offset_at(row, column);
        self.moved();
    }

    /// Moves the drawn rows by `delta`, as the wheel does. The cursor stays.
    pub fn scroll_by(&mut self, delta: isize, width: u16, height: u16) {
        self.scroll = self
            .visible_scroll(width, height)
            .saturating_add_signed(delta)
            .min(self.max_scroll(width, height));
        self.follow = false;
    }

    fn max_scroll(&self, width: u16, height: u16) -> usize {
        self.rows(width)
            .len()
            .saturating_sub(usize::from(height.max(1)))
    }

    /// The first row to draw: the reader's choice, moved just enough to show
    /// the cursor after it moved.
    pub fn visible_scroll(&self, width: u16, height: u16) -> usize {
        self.view(width, height).scroll
    }

    /// Everything one frame draws, from a single wrap of the memo. Why one:
    /// the rows, the scroll and the cursor each need the whole wrap.
    pub fn view(&self, width: u16, height: u16) -> MemoView<'_> {
        let rows = self.rows(width);
        let row = Self::row_of(&rows, self.cursor);
        let cursor = (row, self.column_in(rows[row], self.cursor));
        let height = usize::from(height.max(1));
        let mut scroll = self.scroll;
        if self.follow {
            if row < scroll {
                scroll = row;
            } else if row >= scroll + height {
                scroll = row + 1 - height;
            }
        }
        let scroll = scroll.min(rows.len().saturating_sub(height));
        MemoView {
            rows,
            scroll,
            cursor,
        }
    }

    /// Keeps the scroll a frame drew. Why after drawing: only the drawn
    /// popup knows its size, and drawing must not change state.
    pub fn keep_scroll(&mut self, scroll: usize) {
        self.scroll = scroll;
    }

    pub fn handle_key(
        &mut self,
        key: &crate::input::TerminalKey,
        width: u16,
        height: u16,
    ) -> MemoKey {
        if key.kind == KeyEventKind::Release {
            return MemoKey::Ignored;
        }
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        let plain = modifiers.difference(KeyModifiers::SHIFT).is_empty();
        let ctrl = modifiers == KeyModifiers::CONTROL;
        let page = isize::try_from(height.max(1)).unwrap_or(isize::MAX);
        let inserted = |editor: &mut Self, text: &str| match editor.insert_text(text) {
            Ok(_) => MemoKey::Handled,
            Err(MemoTooLarge) => MemoKey::TooLarge,
        };
        match code {
            KeyCode::Enter if plain => return inserted(self, "\n"),
            KeyCode::Tab if modifiers.is_empty() => return inserted(self, "\t"),
            KeyCode::Left if plain => {
                self.cursor = self.previous();
                self.moved();
            }
            KeyCode::Char('b') if ctrl => {
                self.cursor = self.previous();
                self.moved();
            }
            KeyCode::Right if plain => {
                self.cursor = self.next();
                self.moved();
            }
            KeyCode::Char('f') if ctrl => {
                self.cursor = self.next();
                self.moved();
            }
            KeyCode::Up if plain => self.move_rows(-1, width),
            KeyCode::Down if plain => self.move_rows(1, width),
            KeyCode::PageUp if plain => self.move_rows(-page, width),
            KeyCode::PageDown if plain => self.move_rows(page, width),
            KeyCode::Home if ctrl => {
                self.cursor = 0;
                self.moved();
            }
            KeyCode::End if ctrl => {
                self.cursor = self.text.len();
                self.moved();
            }
            KeyCode::Home if plain => {
                self.cursor = self.line_start();
                self.moved();
            }
            KeyCode::Char('a') if ctrl => {
                self.cursor = self.line_start();
                self.moved();
            }
            KeyCode::End if plain => {
                self.cursor = self.line_end();
                self.moved();
            }
            KeyCode::Char('e') if ctrl => {
                self.cursor = self.line_end();
                self.moved();
            }
            KeyCode::Backspace if plain => self.remove(self.previous(), self.cursor),
            KeyCode::Char('h') if ctrl => self.remove(self.previous(), self.cursor),
            KeyCode::Delete if plain => self.remove(self.cursor, self.next()),
            KeyCode::Char('d') if ctrl => self.remove(self.cursor, self.next()),
            _ => {
                // Explicit text from the host is authoritative, including
                // AltGr and composed input.
                if let Some(text) = key.generated_text.as_deref().filter(|t| !t.is_empty()) {
                    return inserted(self, text);
                }
                return match crate::input::keybind_help_text_char(key) {
                    Some(ch) => inserted(self, &ch.to_string()),
                    None => MemoKey::Ignored,
                };
            }
        }
        MemoKey::Handled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::TerminalKey;

    fn memo(text: &str) -> MemoEditor {
        let mut memo = MemoEditor::default();
        memo.insert_text(text).expect("fits");
        memo
    }

    fn press(memo: &mut MemoEditor, code: KeyCode, modifiers: KeyModifiers) -> MemoKey {
        memo.handle_key(&TerminalKey::new(code, modifiers), 10, 3)
    }

    fn row_texts(memo: &MemoEditor, width: u16) -> Vec<&str> {
        memo.rows(width)
            .iter()
            .map(|row| &memo.as_str()[row.start..row.end])
            .collect()
    }

    #[test]
    fn pasted_text_keeps_lines_and_tabs_and_drops_controls() {
        let memo = memo("one\r\ntwo\rthree\n\tfour\x1b[31m\x07");
        assert_eq!(memo.as_str(), "one\ntwo\nthree\n\tfour[31m");
        assert_eq!(memo.line_count(), 4);
        assert_eq!(memo.cursor, memo.as_str().len());
    }

    #[test]
    fn paste_lands_at_the_cursor() {
        let mut memo = memo("ab");
        press(&mut memo, KeyCode::Left, KeyModifiers::NONE);
        memo.insert_text("1\n2").expect("fits");
        assert_eq!(memo.as_str(), "a1\n2b");
        assert_eq!(memo.cursor, "a1\n2".len());
    }

    #[test]
    fn a_memo_refuses_text_past_its_limit_and_keeps_what_it_had() {
        let mut memo = memo(&"x".repeat(MEMO_MAX_BYTES - 1));
        assert_eq!(memo.insert_text("yz"), Err(MemoTooLarge));
        assert_eq!(memo.as_str().len(), MEMO_MAX_BYTES - 1);
        assert_eq!(memo.insert_text("y"), Ok(true));
        assert_eq!(
            press(&mut memo, KeyCode::Char('z'), KeyModifiers::NONE),
            MemoKey::TooLarge
        );
        assert_eq!(memo.as_str().len(), MEMO_MAX_BYTES);
    }

    #[test]
    fn empty_or_control_only_text_changes_nothing() {
        let mut memo = MemoEditor::default();
        assert_eq!(memo.insert_text(""), Ok(false));
        assert_eq!(memo.insert_text("\x1b\x07"), Ok(false));
        assert!(memo.is_empty());
    }

    #[test]
    fn rows_wrap_by_cells_and_keep_empty_lines() {
        let memo = memo("abcdef\n\n中文中文\tx");
        assert_eq!(
            row_texts(&memo, 4),
            ["abcd", "ef", "", "中文", "中文", "\t", "x"]
        );
        let row = memo.rows(4)[1];
        assert!(row.line_end);
        assert!(!memo.rows(4)[0].line_end);
    }

    #[test]
    fn a_half_width_kana_with_a_voiced_mark_takes_two_cells_as_drawn() {
        let memo = memo("ｶﾞX");
        assert_eq!(memo.cursor_cell(10), (0, 3));
    }

    #[test]
    fn a_grapheme_wider_than_the_row_gets_a_row_of_its_own() {
        let memo = memo("a中b");
        assert_eq!(row_texts(&memo, 1), ["a", "中", "b"]);
    }

    #[test]
    fn enter_breaks_the_line_and_backspace_joins_it() {
        let mut memo = memo("ab");
        press(&mut memo, KeyCode::Left, KeyModifiers::NONE);
        press(&mut memo, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(memo.as_str(), "a\nb");
        press(&mut memo, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(memo.as_str(), "ab");
        press(&mut memo, KeyCode::Delete, KeyModifiers::NONE);
        assert_eq!(memo.as_str(), "a");
    }

    #[test]
    fn typed_characters_and_tab_go_in_at_the_cursor() {
        let mut memo = MemoEditor::default();
        press(&mut memo, KeyCode::Char('X'), KeyModifiers::SHIFT);
        press(&mut memo, KeyCode::Tab, KeyModifiers::NONE);
        let composed = TerminalKey::new(KeyCode::Char('a'), KeyModifiers::NONE)
            .with_generated_text(Some("あ".into()));
        memo.handle_key(&composed, 10, 3);
        assert_eq!(memo.as_str(), "X\tあ");
    }

    #[test]
    fn keys_the_memo_does_not_use_are_left_to_the_popup() {
        let mut memo = memo("a");
        for (code, modifiers) in [
            (KeyCode::Esc, KeyModifiers::NONE),
            (KeyCode::Char('s'), KeyModifiers::CONTROL),
            (KeyCode::Char('v'), KeyModifiers::CONTROL),
        ] {
            assert_eq!(press(&mut memo, code, modifiers), MemoKey::Ignored);
        }
        assert_eq!(memo.as_str(), "a");
    }

    #[test]
    fn home_and_end_go_to_the_ends_of_the_line_and_ctrl_to_the_memo() {
        let mut memo = memo("one\ntwo\nsix");
        memo.cursor = 5;
        press(&mut memo, KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(memo.cursor, 4);
        press(&mut memo, KeyCode::End, KeyModifiers::NONE);
        assert_eq!(memo.cursor, 7);
        press(&mut memo, KeyCode::Home, KeyModifiers::CONTROL);
        assert_eq!(memo.cursor, 0);
        press(&mut memo, KeyCode::End, KeyModifiers::CONTROL);
        assert_eq!(memo.cursor, memo.as_str().len());
    }

    #[test]
    fn up_and_down_move_by_drawn_rows_and_keep_the_column() {
        // Rows at width 10: "0123456789", "ab", "", "wxyz".
        let mut memo = memo("0123456789ab\n\nwxyz");
        memo.cursor = 7;
        press(&mut memo, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(memo.cursor, 12, "short row: its end");
        press(&mut memo, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(memo.cursor, 13, "empty line");
        press(&mut memo, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            memo.cursor,
            memo.as_str().len(),
            "goal 7 past the last row's end"
        );
        press(&mut memo, KeyCode::Up, KeyModifiers::NONE);
        press(&mut memo, KeyCode::Up, KeyModifiers::NONE);
        press(&mut memo, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(memo.cursor, 7, "the goal column comes back");
        press(&mut memo, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(memo.cursor, 0, "up from the first row goes to the start");
    }

    #[test]
    fn down_on_a_wrapped_row_stays_on_the_drawn_row_below() {
        let mut memo = memo("0123456789abcdefghijkl");
        memo.cursor = 15;
        press(&mut memo, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(memo.cursor_cell(10), (2, 2));
        memo.cursor = 5;
        memo.goal = Some(20);
        press(&mut memo, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            memo.cursor_cell(10),
            (1, 9),
            "the last cell, not the next row"
        );
    }

    #[test]
    fn the_cursor_at_a_wrap_shows_at_the_start_of_the_next_row() {
        let mut memo = memo("0123456789ab");
        memo.cursor = 10;
        assert_eq!(memo.cursor_cell(10), (1, 0));
        memo.cursor = 12;
        assert_eq!(memo.cursor_cell(10), (1, 2));
        let wide = self::memo("中文");
        assert_eq!(wide.cursor_cell(10), (0, 4));
    }

    #[test]
    fn page_keys_move_by_the_drawn_height() {
        let mut memo = memo("1\n2\n3\n4\n5\n6\n7");
        memo.cursor = 0;
        press(&mut memo, KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(memo.cursor_cell(10), (3, 0));
        press(&mut memo, KeyCode::PageUp, KeyModifiers::NONE);
        assert_eq!(memo.cursor_cell(10), (0, 0));
    }

    #[test]
    fn a_click_puts_the_cursor_on_the_cell() {
        let mut memo = memo("中文x\nab");
        memo.place_cursor(0, 3, 10);
        assert_eq!(
            memo.cursor,
            "中".len(),
            "the right half of 文 goes before it"
        );
        memo.place_cursor(0, 40, 10);
        assert_eq!(memo.cursor, "中文x".len());
        memo.place_cursor(9, 1, 10);
        assert_eq!(
            memo.cursor,
            "中文x\na".len(),
            "past the last row: the last row"
        );
    }

    #[test]
    fn the_drawn_rows_follow_the_cursor_until_the_wheel_moves_them() {
        let mut memo = memo("1\n2\n3\n4\n5\n6\n7");
        assert_eq!(memo.visible_scroll(10, 3), 4);
        memo.scroll_by(-3, 10, 3);
        assert_eq!(memo.visible_scroll(10, 3), 1);
        memo.scroll_by(-9, 10, 3);
        assert_eq!(memo.visible_scroll(10, 3), 0);
        memo.scroll_by(99, 10, 3);
        assert_eq!(memo.visible_scroll(10, 3), 4, "never past the last row");
        memo.keep_scroll(0);
        press(&mut memo, KeyCode::Home, KeyModifiers::CONTROL);
        press(&mut memo, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(memo.visible_scroll(10, 3), 0);
        press(&mut memo, KeyCode::End, KeyModifiers::CONTROL);
        assert_eq!(memo.visible_scroll(10, 3), 4);
    }

    #[test]
    fn edits_keep_the_cursor_on_grapheme_boundaries() {
        let mut memo = memo("e\u{301}中👩‍💻");
        for expected in ["e\u{301}中", "e\u{301}", ""] {
            press(&mut memo, KeyCode::Backspace, KeyModifiers::NONE);
            assert_eq!(memo.as_str(), expected);
        }
        let mut memo = memo_with_cursor("\u{301}x", 0);
        memo.insert_text("e").expect("fits");
        assert_eq!(memo.cursor, "e\u{301}".len());
    }

    fn memo_with_cursor(text: &str, cursor: usize) -> MemoEditor {
        let mut memo = memo(text);
        memo.cursor = cursor;
        memo
    }

    #[test]
    fn kept_rows_give_way_to_an_edit_and_to_another_width() {
        let mut memo = memo("abcdef");
        memo.keep_rows(4);
        assert_eq!(row_texts(&memo, 4), ["abcd", "ef"]);
        memo.insert_text("gh").expect("fits");
        assert_eq!(row_texts(&memo, 4), ["abcd", "efgh"]);
        memo.keep_rows(4);
        press(&mut memo, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(row_texts(&memo, 4), ["abcd", "efg"]);
        assert_eq!(row_texts(&memo, 3), ["abc", "def", "g"]);
    }

    #[test]
    fn clear_empties_the_memo() {
        let mut memo = memo("a\nb");
        memo.clear();
        assert!(memo.is_empty());
        assert_eq!(memo.cursor_cell(10), (0, 0));
    }
}
