//! The editor's preview tab: a header, then the body drawn by the module for
//! the file's [`PreviewKind`].
use super::*;
use crate::model::PreviewKind;
use gpui::Div;

pub(super) mod ansi;
pub(super) mod cast;
pub(super) mod diff;
mod image;
pub(super) mod json;
mod markdown;
pub(super) mod notebook;
pub(super) mod table;

impl HerdrApp {
    /// A preview tab. Text kinds draw the text the document holds now, so
    /// edits show before they are saved; images draw their bytes.
    pub(super) fn render_preview(&mut self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let kind = crate::model::preview_kind(path);
        let edit_path = path.to_owned();
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(rgb(color::muted()))
            .border_b_1()
            .border_color(rgb(color::border()))
            .child(
                div()
                    .text_color(rgb(color::text()))
                    .child(self.shown_path(path)),
            )
            .when(!kind.is_some_and(PreviewKind::opens_directly), |this| {
                this.child(
                    div()
                        .id("preview-edit")
                        .cursor_pointer()
                        .text_color(rgb(color::accent()))
                        .child("edit")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_file(edit_path.clone(), cx);
                        })),
                )
            });
        let body = match kind {
            Some(PreviewKind::Image) => self.render_image_preview(path),
            Some(PreviewKind::Diff) => {
                let text = self.preview_source(path, cx);
                diff::render(path, &text, self.terminal.read(cx).font())
            }
            Some(PreviewKind::Csv | PreviewKind::Tsv) => self.render_table_preview(path, cx),
            Some(PreviewKind::Json | PreviewKind::JsonLines) => {
                self.render_json_preview(path, self.terminal.read(cx).font(), cx)
            }
            Some(PreviewKind::Ansi) => self.render_ansi_preview(path, cx),
            Some(PreviewKind::Cast | PreviewKind::CastGz) => self.render_cast_preview(path, cx),
            Some(PreviewKind::Notebook) => self.render_notebook_preview(path, cx),
            Some(PreviewKind::Markdown) | None => {
                markdown::render(path, self.preview_source(path, cx))
            }
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(color::panel()))
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// Brings the state a preview keeps between frames (a table, a parsed
    /// tree) up to the text the document holds now.
    pub(in crate::app) fn sync_preview(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match crate::model::preview_kind(path) {
            Some(kind @ (PreviewKind::Csv | PreviewKind::Tsv)) => {
                if let Some(delimiter) = kind.delimiter() {
                    self.sync_table(path, delimiter, window, cx);
                }
            }
            Some(kind @ (PreviewKind::Json | PreviewKind::JsonLines)) => {
                self.sync_json(path, kind == PreviewKind::JsonLines, cx);
            }
            Some(PreviewKind::Ansi) => self.sync_ansi(path, cx),
            Some(PreviewKind::Notebook) => self.sync_notebook(path, cx),
            Some(kind @ (PreviewKind::Cast | PreviewKind::CastGz)) => {
                self.sync_cast(path, kind == PreviewKind::CastGz, window, cx);
            }
            _ => {}
        }
    }

    /// The text a text preview draws: the editor's, with unsaved edits, or
    /// the document's when no editor is open.
    fn preview_source(&self, path: &str, cx: &App) -> String {
        self.editors
            .get(path)
            .map(|editor| editor.read(cx).value().to_string())
            .or_else(|| {
                self.model
                    .document(path)
                    .map(|document| document.text.clone())
            })
            .unwrap_or_default()
    }
}

/// The note under a preview that stopped at the line or byte limit.
fn truncated_note() -> Div {
    div().pt_2().text_color(rgb(color::muted())).child(format!(
        "… the rest is not shown (previews stop at {} lines or {} MiB)",
        crate::model::PREVIEW_MAX_LINES,
        crate::model::PREVIEW_MAX_BYTES / (1024 * 1024)
    ))
}
