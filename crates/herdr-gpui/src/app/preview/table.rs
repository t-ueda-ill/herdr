//! CSV and TSV, as a table with a header row. Columns can be resized, and a
//! header click sorts the rows on screen without changing the file.
use gpui::{px, App, Context, IntoElement, ParentElement as _, Styled as _, Window};
use gpui_component::table::{Column, ColumnSort, TableDelegate, TableState};

use super::*;
use crate::tabular::{self, Table};

/// The rows of one file and the order they are shown in.
pub(in crate::app) struct TableView {
    /// The text the rows were read from, so a change re-reads them.
    pub source: String,
    pub truncated: bool,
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
            table: Table::default(),
            order: Vec::new(),
            sort: None,
        };
        view.set_source(source, delimiter);
        view
    }

    /// Re-reads the rows from `source`, keeping the sort.
    pub fn set_source(&mut self, source: &str, delimiter: char) {
        let (shown, truncated) = crate::model::preview_text(source);
        self.source = source.to_owned();
        self.truncated = truncated;
        self.table = tabular::parse(shown, delimiter);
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
        let name = self.table.cell(0, col_ix).to_owned();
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
        let shown = if first.len() < text.len() {
            format!("{first} …")
        } else {
            first.to_owned()
        };
        div().whitespace_nowrap().overflow_hidden().child(shown)
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        self.body_cell(row_ix, col_ix).to_owned()
    }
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
        // Why the document's text, not the editor's: it is kept in step with
        // the editor, and the editor's value is rebuilt on every read.
        let source = self
            .model
            .document(path)
            .map_or("", |document| document.text.as_str());
        match self.tables.get(path) {
            Some(state) => {
                if state.read(cx).delegate().source != source {
                    state.update(cx, |state, cx| {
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
                });
                self.tables.insert(path.to_owned(), state);
            }
        }
    }

    pub(super) fn render_table_preview(&self, path: &str, cx: &App) -> AnyElement {
        let Some(state) = self.tables.get(path) else {
            return div().into_any_element();
        };
        let view = state.read(cx).delegate();
        if view.is_empty() {
            return div()
                .p_4()
                .text_color(rgb(color::muted()))
                .child("the file is empty")
                .into_any_element();
        }
        div()
            .flex_1()
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(gpui_component::table::DataTable::new(state).stripe(true)),
            )
            .when(view.truncated, |this| {
                this.child(div().px_3().child(truncated_note()))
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
}
