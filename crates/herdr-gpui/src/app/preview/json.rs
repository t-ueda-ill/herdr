//! JSON and JSON Lines as a tree that folds on click. A text that does not
//! parse shows where, with a link to that place in the editor.
use std::collections::HashSet;

use super::*;
use crate::json_tree::{self, Document, JsonError, RowKind};

/// Most tree rows drawn at once; fold nodes to see past them.
const MAX_ROWS: usize = 20_000;

pub(in crate::app) struct JsonView {
    /// The text the tree was read from, so a change re-reads it.
    source: String,
    truncated: bool,
    parsed: Result<Document, Unread>,
    /// Nodes folded or unfolded against the default.
    toggled: HashSet<String>,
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
fn read(text: &str, lines: bool) -> (Result<Document, Unread>, bool) {
    let (shown, truncated) = crate::model::preview_text(text);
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
        let (parsed, truncated) = read(&source, lines);
        let toggled = self
            .json_views
            .remove(path)
            .map(|view| view.toggled)
            .unwrap_or_default();
        self.json_views.insert(
            path.to_owned(),
            JsonView {
                source,
                truncated,
                parsed,
                toggled,
            },
        );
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
        let document = match &view.parsed {
            Ok(document) => document,
            Err(Unread::Invalid(error)) => return self.render_json_error(path, view, error, cx),
            Err(Unread::TooLarge) => return render_too_large(path, cx),
        };
        let (rows, cut) = json_tree::rows(document, &view.toggled, MAX_ROWS);
        div()
            .id(SharedString::from(format!("json-preview-{path}")))
            .flex_1()
            .flex()
            .flex_col()
            .px_3()
            .py_2()
            .overflow_y_scroll()
            .font(font)
            .text_sm()
            .children(rows.into_iter().map(|row| {
                let indent = px(16. * row.depth as f32);
                let label = row.label.map(|label| {
                    div()
                        .text_color(rgb(color::accent()))
                        .child(format!("{label}:"))
                });
                let (marker, value, value_color) = match &row.kind {
                    RowKind::Container { array, len, open } => {
                        let (left, right) = if *array { ("[", "]") } else { ("{", "}") };
                        if *open {
                            ("▾ ", left.to_owned(), color::muted())
                        } else if *len == 0 {
                            ("  ", format!("{left}{right}"), color::muted())
                        } else {
                            ("▸ ", format!("{left} {len} {right}"), color::muted())
                        }
                    }
                    RowKind::Close { array } => (
                        "  ",
                        if *array { "]" } else { "}" }.to_owned(),
                        color::muted(),
                    ),
                    RowKind::Null => ("  ", "null".to_owned(), color::muted()),
                    RowKind::Bool(value) => ("  ", value.to_string(), color::working()),
                    RowKind::Number(value) => ("  ", value.clone(), color::working()),
                    RowKind::String(value) => ("  ", format!("{value:?}"), color::done()),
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
                                    if !view.toggled.remove(&id) {
                                        view.toggled.insert(id.clone());
                                    }
                                }
                                cx.notify();
                            }))
                    })
                    .child(div().text_color(rgb(color::muted())).child(marker))
                    .children(label)
                    .child(div().text_color(rgb(value_color)).child(value))
            }))
            .when(cut, |this| {
                this.child(div().pt_2().text_color(rgb(color::muted())).child(format!(
                    "… more than {MAX_ROWS} rows; fold nodes to see the rest"
                )))
            })
            .when(view.truncated, |this| this.child(truncated_note()))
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
            .when(view.truncated, |this| this.child(truncated_note()))
            .into_any_element()
    }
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
            "this JSON is larger than a preview reads ({} lines or {} MiB)",
            crate::model::PREVIEW_MAX_LINES,
            crate::model::PREVIEW_MAX_BYTES / (1024 * 1024)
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

    #[test]
    fn a_json_past_the_preview_limit_is_too_large_not_invalid() {
        let big = format!(
            "[\n{}1\n]\n",
            "1,\n".repeat(crate::model::PREVIEW_MAX_LINES + 1)
        );
        let (parsed, truncated) = read(&big, false);
        assert!(truncated);
        assert!(matches!(parsed, Err(Unread::TooLarge)));
        let (parsed, truncated) = read("[1, 2]", false);
        assert!(!truncated);
        assert!(parsed.is_ok());
        assert!(matches!(read("[1,", false).0, Err(Unread::Invalid(_))));
    }

    #[test]
    fn json_lines_past_the_limit_show_their_whole_lines() {
        let many = "{\"a\": 1}\n".repeat(crate::model::PREVIEW_MAX_LINES + 5);
        let (parsed, truncated) = read(&many, true);
        assert!(truncated);
        assert!(parsed.is_ok());
    }
}
