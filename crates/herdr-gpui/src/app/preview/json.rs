//! JSON and JSON Lines as a tree that folds on click. A text that does not
//! parse shows where, with a link to that place in the editor.
use std::collections::HashSet;

use super::*;
use crate::json_tree::{self, Document, JsonError, Row, RowKind};
use gpui::{uniform_list, ListHorizontalSizingBehavior};

/// Most tree rows listed at once; fold nodes to see past them. Why a
/// limit though only the rows in view are drawn: a fold flattens the tree
/// again, and past this the click lags (about 30 ms here, 0.2 s for the
/// 1.4 million rows an 8 MiB array of numbers makes).
const MAX_ROWS: usize = 200_000;

pub(in crate::app) struct JsonView {
    /// The text the tree was read from, so a change re-reads it.
    source: String,
    truncated: bool,
    parsed: Result<Document, Unread>,
    /// Nodes folded or unfolded against the default.
    toggled: HashSet<String>,
    /// The tree flattened with its folds, kept until the text or a fold
    /// changes rather than built on every frame.
    rows: Vec<Row>,
    /// Whether rows past the limit were left out.
    cut: bool,
    /// The row taking the most columns, which sets a row's width.
    widest: usize,
}

impl JsonView {
    fn new(source: String, lines: bool, toggled: HashSet<String>) -> Self {
        let (parsed, truncated) = read(&source, lines, crate::model::LISTED);
        let mut view = Self {
            source,
            truncated,
            parsed,
            toggled,
            rows: Vec::new(),
            cut: false,
            widest: 0,
        };
        view.flatten();
        view
    }

    /// Folds or unfolds the node `id`.
    fn toggle(&mut self, id: &str) {
        if !self.toggled.remove(id) {
            self.toggled.insert(id.to_owned());
        }
        self.flatten();
    }

    fn flatten(&mut self) {
        (self.rows, self.cut) = match &self.parsed {
            Ok(document) => json_tree::rows(document, &self.toggled, MAX_ROWS),
            Err(_) => (Vec::new(), false),
        };
        self.widest = json_tree::widest(&self.rows);
    }
}

/// Why a JSON preview shows no tree.
enum Unread {
    /// A JSON text past the preview's limit. Why not parsed: the cut
    /// leaves its brackets open, and would read as a syntax error.
    TooLarge,
    Invalid(JsonError),
}

/// Reads the part of `text` a preview draws: a JSON text, or with `lines`
/// one value per line; and whether any of it was left out. A cut JSON
/// Lines text keeps its whole lines, which still read.
fn read(
    text: &str,
    lines: bool,
    limits: crate::model::TextLimits,
) -> (Result<Document, Unread>, bool) {
    let (shown, truncated) = crate::model::preview_text(text, limits);
    let parsed = if lines {
        json_tree::parse_lines(shown).map_err(Unread::Invalid)
    } else if truncated {
        Err(Unread::TooLarge)
    } else {
        json_tree::parse(shown)
            .map(Document::Value)
            .map_err(Unread::Invalid)
    };
    (parsed, truncated)
}

impl HerdrApp {
    pub(in crate::app) fn sync_json(&mut self, path: &str, lines: bool) {
        let open = &self.model.previews;
        self.json_views.retain(|shown, _| open.contains(shown));
        let source = super::preview_source(&self.model, path);
        if self
            .json_views
            .get(path)
            .is_some_and(|view| view.source == source)
        {
            return;
        }
        let source = source.to_owned();
        let toggled = self
            .json_views
            .remove(path)
            .map(|view| view.toggled)
            .unwrap_or_default();
        self.json_views
            .insert(path.to_owned(), JsonView::new(source, lines, toggled));
    }

    pub(super) fn render_json_preview(
        &self,
        path: &str,
        font: Font,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(view) = self.json_views.get(path) else {
            return div().into_any_element();
        };
        match &view.parsed {
            Ok(_) => {}
            Err(Unread::Invalid(error)) => return self.render_json_error(path, view, error, cx),
            Err(Unread::TooLarge) => return render_too_large(path, cx),
        }
        let key = path.to_owned();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .px_3()
            .py_2()
            .font(font)
            .text_sm()
            .child(
                uniform_list(
                    SharedString::from(format!("json-preview-{path}")),
                    view.rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        let Some(view) = this.json_views.get(&key) else {
                            return Vec::new();
                        };
                        view.rows
                            .get(range)
                            .unwrap_or_default()
                            .iter()
                            .map(|row| draw_row(&key, row, cx))
                            .collect()
                    }),
                )
                .with_width_from_item(Some(view.widest))
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .flex_1(),
            )
            .when(view.cut, |this| {
                this.child(div().pt_2().text_color(rgb(color::muted())).child(format!(
                    "… more than {MAX_ROWS} rows; fold nodes to see the rest"
                )))
            })
            .when(view.truncated, |this| {
                this.child(truncated_note(crate::model::LISTED))
            })
            .into_any_element()
    }

    fn render_json_error(
        &self,
        path: &str,
        view: &JsonView,
        error: &JsonError,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let at = json_tree::offset_of(&view.source, error.line, error.column);
        let path = path.to_owned();
        div()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_color(rgb(color::blocked()))
                    .child(format!("not valid JSON: {}", error.message)),
            )
            .child(
                div()
                    .id("json-error-edit")
                    .cursor_pointer()
                    .text_color(rgb(color::accent()))
                    .child(format!(
                        "edit at line {}, column {}",
                        error.line, error.column
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.model.main = Some(MainTab::Document(path.clone()));
                        if let Some(editor) = this.editors.get(&path) {
                            editor.update(cx, |editor, cx| {
                                editor.set_selected_range(at..at, cx);
                                editor.focus(window, cx);
                            });
                        }
                        cx.notify();
                    })),
            )
            .when(view.truncated, |this| {
                this.child(truncated_note(crate::model::LISTED))
            })
            .into_any_element()
    }
}

/// One tree row, folding or unfolding its node on click.
fn draw_row(path: &str, row: &Row, cx: &mut Context<HerdrApp>) -> AnyElement {
    let indent = px(16. * row.depth as f32);
    let label = row.label.as_ref().map(|label| {
        div()
            .text_color(rgb(color::accent()))
            .child(format!("{}:", json_tree::clip(label)))
    });
    let (marker, value) = json_tree::text(&row.kind);
    let value_color = match &row.kind {
        RowKind::Bool(_) | RowKind::Number(_) => color::working(),
        RowKind::String(_) => color::done(),
        RowKind::Container { .. } | RowKind::Close { .. } | RowKind::Null => color::muted(),
    };
    let toggles = matches!(row.kind, RowKind::Container { len, .. } if len > 0);
    let id = row.id.clone();
    let path = path.to_owned();
    div()
        .id(SharedString::from(format!("json-row-{}", row.id)))
        .flex()
        .flex_row()
        .gap_1()
        .pl(indent)
        .whitespace_nowrap()
        .when(toggles, |this| {
            this.cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(view) = this.json_views.get_mut(&path) {
                        view.toggle(&id);
                    }
                    cx.notify();
                }))
        })
        .child(div().text_color(rgb(color::muted())).child(marker))
        .children(label)
        .child(div().text_color(rgb(value_color)).child(value))
        .into_any_element()
}

/// The note for a JSON text past the preview's limit, with the way to it
/// in the editor.
fn render_too_large(path: &str, cx: &mut Context<HerdrApp>) -> AnyElement {
    let path = path.to_owned();
    div()
        .p_4()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().text_color(rgb(color::muted())).child(format!(
            "this JSON is larger than a preview reads ({})",
            crate::model::LISTED.describe()
        )))
        .child(
            div()
                .id("json-too-large-edit")
                .cursor_pointer()
                .text_color(rgb(color::accent()))
                .child("open in the editor")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.model.main = Some(MainTab::Document(path.clone()));
                    cx.notify();
                })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: crate::model::TextLimits = crate::model::TextLimits {
        lines: 3,
        bytes: 100,
    };

    #[test]
    fn a_json_past_the_preview_limit_is_too_large_not_invalid() {
        let (parsed, truncated) = read("[\n1,\n2,\n3\n]\n", false, SMALL);
        assert!(truncated);
        assert!(matches!(parsed, Err(Unread::TooLarge)));
        let (parsed, truncated) = read("[1, 2]", false, SMALL);
        assert!(!truncated);
        assert!(parsed.is_ok());
        assert!(matches!(
            read("[1,", false, SMALL).0,
            Err(Unread::Invalid(_))
        ));
    }

    #[test]
    fn folding_a_node_rebuilds_the_rows_and_a_new_text_keeps_the_folds() {
        let mut view = JsonView::new(
            r#"{"a": {"b": {"c": 1}}}"#.to_owned(),
            false,
            HashSet::new(),
        );
        assert_eq!(view.rows.len(), 5);
        view.toggle("/a/b");
        assert_eq!(view.rows.len(), 7);
        let view = JsonView::new(r#"{"a": {"b": {"c": 2}}}"#.to_owned(), false, view.toggled);
        assert_eq!(view.rows.len(), 7);
    }

    #[test]
    fn rows_past_the_limit_are_cut_and_said_so() {
        assert_eq!(MAX_ROWS, 200_000);
        let many = format!("[{}0]", "0,".repeat(MAX_ROWS));
        let view = JsonView::new(many, false, HashSet::new());
        assert_eq!(view.rows.len(), MAX_ROWS);
        assert!(view.cut);
    }

    #[test]
    fn json_lines_past_the_limit_show_their_whole_lines() {
        let (parsed, truncated) = read("{\"a\": 1}\n".repeat(5).as_str(), true, SMALL);
        assert!(truncated);
        assert!(matches!(parsed, Ok(Document::Lines(lines)) if lines.len() == 3));
    }
}
