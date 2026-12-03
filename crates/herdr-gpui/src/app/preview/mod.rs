//! The editor's preview tab: a header, then the body drawn by the module for
//! the file's [`PreviewKind`].
use super::*;
use crate::model::{PreviewKind, PreviewText};
use gpui::{Div, Font};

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
                let font = self.terminal.read(cx).font();
                diff::render(path, self.preview_text(path), font)
            }
            Some(PreviewKind::Csv | PreviewKind::Tsv) => self.render_table_preview(path, cx),
            Some(PreviewKind::Json | PreviewKind::JsonLines) => {
                self.render_json_preview(path, self.terminal.read(cx).font(), cx)
            }
            Some(PreviewKind::Ansi) => self.render_ansi_preview(path, cx),
            Some(PreviewKind::Cast | PreviewKind::CastGz) => self.render_cast_preview(path, cx),
            Some(PreviewKind::Notebook) => self.render_notebook_preview(path, cx),
            // Why not an error: no tab opens for HTML or unknown kinds, and
            // drawing the source keeps the match total without a dead branch.
            Some(PreviewKind::Markdown | PreviewKind::Html) | None => {
                markdown::render(path, self.preview_text(path))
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
                self.sync_json(path, kind == PreviewKind::JsonLines);
            }
            Some(PreviewKind::Ansi) => self.sync_ansi(path),
            Some(PreviewKind::Notebook) => self.sync_notebook(path),
            Some(kind @ (PreviewKind::Cast | PreviewKind::CastGz)) => {
                self.sync_cast(path, kind == PreviewKind::CastGz, window);
            }
            _ => {}
        }
    }

    /// The text preview of `path`, from the document's text, which follows
    /// the editor's unsaved edits. Built again only when that text changed.
    fn preview_text(&mut self, path: &str) -> &PreviewText {
        let text = self
            .model
            .document(path)
            .map_or("", |document| document.text.as_str());
        // Why compared, not versioned: several places write a document's
        // text, and a comparison cannot miss one of them.
        let stale = self
            .preview_texts
            .get(path)
            .is_none_or(|preview| !preview.is_of(text));
        if stale {
            self.preview_texts
                .insert(path.to_owned(), PreviewText::new(text));
        }
        &self.preview_texts[path]
    }
}

/// The text a preview reads: the document's, which follows the editor's
/// unsaved edits. A free function so callers can still change other fields
/// of the app while holding it.
fn preview_source<'a>(model: &'a crate::model::Model, path: &str) -> &'a str {
    model
        .document(path)
        .map_or("", |document| document.text.as_str())
}

/// The note under a preview that stopped at the line or byte limit.
fn truncated_note() -> Div {
    div().pt_2().text_color(rgb(color::muted())).child(format!(
        "… the rest is not shown (previews stop at {} lines or {} MiB)",
        crate::model::PREVIEW_MAX_LINES,
        crate::model::PREVIEW_MAX_BYTES / (1024 * 1024)
    ))
}
