//! CSV and TSV, as a table with a header row. Columns can be resized, and a
//! header click sorts the rows on screen without changing the file. A
//! double-clicked cell is edited in a bar above the table; saving it writes
//! only that field back into the editor's text, as one undoable edit.
use gpui::{
    px, App, Context, Entity, IntoElement, ParentElement as _, Styled as _, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::table::{Column, ColumnSort, TableDelegate, TableEvent, TableState};

use super::*;
use crate::tabular::{self, Table};

/// The rows of one file and the order they are shown in.
pub(in crate::app) struct TableView {
    /// The text the rows were read from, so a change re-reads them.
    pub source: String,
    pub truncated: bool,
    delimiter: char,
    table: Table,
    /// Indices of the body rows (after the header) in display order.
    order: Vec<usize>,
    sort: Option<(usize, ColumnSort)>,
}

impl TableView {
    pub fn new(source: &str, delimiter: char) -> Self {
        let mut view = Self {
            source: String::new(),
            truncated: false,
            delimiter,
            table: Table::default(),
            order: Vec::new(),
            sort: None,
        };
        view.set_source(source, delimiter);
        view
    }

    /// Re-reads the rows from `source`, keeping the sort.
    pub fn set_source(&mut self, source: &str, delimiter: char) {
        let (shown, truncated) = crate::model::preview_text(source, crate::model::LISTED);
        self.source = source.to_owned();
        self.truncated = truncated;
        self.delimiter = delimiter;
        self.table = tabular::parse(shown, delimiter);
        // Why dropped: the cut can fall inside a quoted record, whose rest
        // would show as empty cells, and editing one would write delimiters
        // into that field.
        if truncated && self.table.unclosed {
            self.table.rows.pop();
            self.table.spans.pop();
            self.table.columns = self.table.rows.iter().map(Vec::len).max().unwrap_or(0);
        }
        self.order = (0..self.body_rows()).collect();
        if let Some((column, sort)) = self.sort {
            self.apply_sort(column, sort);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.table.rows.is_empty()
    }

    fn body_rows(&self) -> usize {
        self.table.rows.len().saturating_sub(1)
    }

    fn apply_sort(&mut self, column: usize, sort: ColumnSort) {
        self.order = (0..self.body_rows()).collect();
        let table = &self.table;
        match sort {
            ColumnSort::Ascending => self.order.sort_by(|a, b| {
                tabular::compare_cells(table.cell(a + 1, column), table.cell(b + 1, column))
            }),
            ColumnSort::Descending => self.order.sort_by(|a, b| {
                tabular::compare_cells(table.cell(b + 1, column), table.cell(a + 1, column))
            }),
            ColumnSort::Default => {}
        }
        self.sort = (sort != ColumnSort::Default).then_some((column, sort));
    }

    /// The file's row (the header is 0) shown at `row`, a body row in display
    /// order.
    pub fn source_row(&self, row: usize) -> Option<usize> {
        self.order.get(row).map(|row| row + 1)
    }

    /// The text edit that sets the cell at the file's `row` and `column` to
    /// `value`. Why the file's row: a sort while the cell is edited moves
    /// the display rows, not the record being edited.
    pub fn edit(
        &self,
        row: usize,
        column: usize,
        value: &str,
    ) -> Option<(std::ops::Range<usize>, String)> {
        self.table.edit(row, column, value, self.delimiter)
    }

    /// Column `column`'s name as drawn, clipped like a cell.
    fn header(&self, column: usize) -> std::borrow::Cow<'_, str> {
        crate::model::clip_row(self.table.cell(0, column), crate::model::ROW_MAX_CHARS)
    }

    fn body_cell(&self, row: usize, column: usize) -> &str {
        self.order
            .get(row)
            .map_or("", |&row| self.table.cell(row + 1, column))
    }
}

impl TableDelegate for TableView {
    fn columns_count(&self, _: &App) -> usize {
        self.table.columns
    }

    fn rows_count(&self, _: &App) -> usize {
        self.body_rows()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let name = self.header(col_ix).into_owned();
        Column::new(format!("c{col_ix}"), name)
            .width(px(140.))
            .min_width(px(40.))
            .resizable(true)
            .sortable()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        self.apply_sort(col_ix, sort);
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        // A cell with line breaks shows its first line; the rest would push
        // the row taller than its neighbours.
        let text = self.body_cell(row_ix, col_ix);
        let first = text.lines().next().unwrap_or_default();
        let clipped = crate::model::clip_row(first, crate::model::ROW_MAX_CHARS);
        let shown = if first.len() < text.len() && clipped.len() == first.len() {
            format!("{first} …")
        } else {
            clipped.into_owned()
        };
        div().whitespace_nowrap().overflow_hidden().child(shown)
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        self.body_cell(row_ix, col_ix).to_owned()
    }
}

/// A CSV or TSV preview's table and its event subscription.
pub(in crate::app) struct TablePreview {
    pub state: Entity<TableState<TableView>>,
    _events: Subscription,
}

/// A cell being edited in the bar above its table.
pub(in crate::app) struct CellEdit {
    path: String,
    /// The file's row (the header is 0), fixed when the edit starts, and the
    /// column.
    row: usize,
    column: usize,
    /// The editor text the edit was started against.
    source: String,
    input: Entity<InputState>,
    _events: Subscription,
}

impl HerdrApp {
    /// Keeps the table of a CSV or TSV preview in step with the text the
    /// document holds, making it on first sight.
    pub(in crate::app) fn sync_table(
        &mut self,
        path: &str,
        delimiter: char,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = &self.model.previews;
        self.tables.retain(|shown, _| open.contains(shown));
        if self
            .cell_edit
            .as_ref()
            .is_some_and(|edit| !open.contains(&edit.path))
        {
            self.cell_edit = None;
        }
        let source = super::preview_source(&self.model, path);
        match self.tables.get(path) {
            Some(table) => {
                if table.state.read(cx).delegate().source != source {
                    table.state.update(cx, |state, cx| {
                        state.delegate_mut().set_source(source, delimiter);
                        state.refresh(cx);
                    });
                }
            }
            None => {
                let view = TableView::new(source, delimiter);
                let state = cx.new(|cx| {
                    TableState::new(view, window, cx)
                        .col_movable(false)
                        .row_selectable(false)
                        .cell_selectable(true)
                });
                let watched = path.to_owned();
                let events = cx.subscribe_in(
                    &state,
                    window,
                    move |this, _, event: &TableEvent, window, cx| {
                        if let TableEvent::DoubleClickedCell(row, column) = event {
                            this.start_cell_edit(watched.clone(), *row, *column, window, cx);
                        }
                    },
                );
                self.tables.insert(
                    path.to_owned(),
                    TablePreview {
                        state,
                        _events: events,
                    },
                );
            }
        }
    }

    fn start_cell_edit(
        &mut self,
        path: String,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self.tables.get(&path) else {
            return;
        };
        let view = table.state.read(cx).delegate();
        let value = view.body_cell(row, column).to_owned();
        let source = view.source.clone();
        let Some(row) = view.source_row(row) else {
            return;
        };
        // Why not here: the bar's input is one line, and saving would join
        // the cell's lines.
        if value.contains(['\n', '\r']) {
            self.model.status = "this cell has line breaks; edit it in the editor".into();
            cx.notify();
            return;
        }
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(value, window, cx);
            state
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.save_cell_edit(window, cx);
            }
        });
        self.cell_edit = Some(CellEdit {
            path,
            row,
            column,
            source,
            input,
            _events: events,
        });
        cx.notify();
    }

    /// Writes the edited cell into the editor's text, replacing only its
    /// field, so undo and save work as for any edit.
    pub(in crate::app) fn save_cell_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.cell_edit.take() else {
            return;
        };
        let Some(editor) = self.editors.get(&edit.path).cloned() else {
            self.model.status = "open the file in the editor to edit its cells".into();
            cx.notify();
            return;
        };
        if editor.read(cx).value().as_ref() != edit.source {
            self.model.status = "the file changed while the cell was edited; edit it again".into();
            cx.notify();
            return;
        }
        let value = edit.input.read(cx).value().to_string();
        let change = self.tables.get(&edit.path).and_then(|table| {
            table
                .state
                .read(cx)
                .delegate()
                .edit(edit.row, edit.column, &value)
        });
        if let Some((range, text)) = change {
            editor.update(cx, |editor, cx| {
                editor.set_selected_range(range, cx);
                editor.replace(text, window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn render_table_preview(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(table) = self.tables.get(path) else {
            return div().into_any_element();
        };
        let view = table.state.read(cx).delegate();
        if view.is_empty() {
            return div()
                .p_4()
                .text_color(rgb(color::muted()))
                .child("the file is empty")
                .into_any_element();
        }
        let edit = self
            .cell_edit
            .as_ref()
            .filter(|edit| edit.path == path)
            .map(|edit| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .border_b_1()
                    .border_color(rgb(color::border()))
                    .child(div().text_color(rgb(color::muted())).child(format!(
                        "row {}, {}",
                        edit.row,
                        view.header(edit.column)
                    )))
                    .child(div().flex_1().child(Input::new(&edit.input)))
                    .child(
                        div()
                            .id("cell-save")
                            .cursor_pointer()
                            .text_color(rgb(color::accent()))
                            .child("save")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_cell_edit(window, cx)),
                            ),
                    )
                    .child(
                        div()
                            .id("cell-cancel")
                            .cursor_pointer()
                            .text_color(rgb(color::muted()))
                            .child("cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cell_edit = None;
                                cx.notify();
                            })),
                    )
            });
        div()
            .flex_1()
            .flex()
            .flex_col()
            .min_h_0()
            .children(edit)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(gpui_component::table::DataTable::new(&table.state).stripe(true)),
            )
            .when(view.truncated, |this| {
                this.child(div().px_3().child(truncated_note(crate::model::LISTED)))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorting_reorders_body_rows_and_survives_a_reread() {
        let mut view = TableView::new("n,v\nb,10\na,9\nc,x\n", ',');
        assert_eq!(view.body_rows(), 3);
        view.apply_sort(1, ColumnSort::Ascending);
        assert_eq!(
            (0..3).map(|row| view.body_cell(row, 0)).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        view.set_source("n,v\nb,10\na,9\nd,1\n", ',');
        assert_eq!(
            (0..3).map(|row| view.body_cell(row, 0)).collect::<Vec<_>>(),
            ["d", "a", "b"]
        );
        view.apply_sort(0, ColumnSort::Descending);
        assert_eq!(view.body_cell(0, 0), "d");
        view.apply_sort(0, ColumnSort::Default);
        assert_eq!(view.body_cell(0, 0), "b");
        assert_eq!(view.body_cell(5, 0), "");
    }

    #[test]
    fn a_record_the_cut_ends_inside_is_left_out() {
        let filler = "x\n".repeat(crate::model::LISTED.lines);
        let view = TableView::new(&format!("a,b\n1,2\n3,\"open\n{filler}end\"\n"), ',');
        assert!(view.truncated);
        assert_eq!(view.body_rows(), 1);
        assert_eq!(view.body_cell(0, 0), "1");
        assert!(view.edit(2, 1, "z").is_none());
        let whole = TableView::new(&format!("a\n{filler}"), ',');
        assert!(whole.truncated);
        assert_eq!(whole.body_rows(), crate::model::LISTED.lines - 1);
    }

    #[test]
    fn a_long_header_is_clipped_like_a_cell() {
        let long = "h".repeat(crate::model::ROW_MAX_CHARS + 5);
        let view = TableView::new(&format!("{long},b\n1,2\n"), ',');
        assert_eq!(
            view.header(0).chars().count(),
            crate::model::ROW_MAX_CHARS + 1
        );
        assert_eq!(view.header(1), "b");
    }

    #[test]
    fn edits_follow_the_display_order() {
        let mut view = TableView::new("n,v\nb,2\na,1\n", ',');
        view.apply_sort(0, ColumnSort::Ascending);
        let row = view.source_row(0).expect("row");
        let (range, text) = view.edit(row, 1, "9").expect("row");
        let mut source = view.source.clone();
        source.replace_range(range, &text);
        assert_eq!(source, "n,v\nb,2\na,9\n");
        assert!(view.source_row(7).is_none());
    }

    #[test]
    fn an_edit_keeps_its_row_when_the_table_is_sorted_again() {
        let mut view = TableView::new("n,v\nb,2\na,1\n", ',');
        let row = view.source_row(0).expect("row");
        view.apply_sort(0, ColumnSort::Ascending);
        let (range, text) = view.edit(row, 1, "9").expect("row");
        let mut source = view.source.clone();
        source.replace_range(range, &text);
        assert_eq!(source, "n,v\nb,9\na,1\n");
    }
}
