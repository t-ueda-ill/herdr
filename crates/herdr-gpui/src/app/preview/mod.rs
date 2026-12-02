//! The editor's preview tab: a header, then the body drawn by the module for
//! the file's [`PreviewKind`].
use super::*;
use crate::model::{PreviewKind, PreviewText};
use gpui::{Div, Font};

pub(super) mod diff;
mod image;
mod markdown;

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

    /// The text preview of `path`, from the document's text, which follows
    /// the editor's unsaved edits. Built again only when that text changed;
    /// previews whose tab has closed are dropped.
    fn preview_text(&mut self, path: &str) -> &PreviewText {
        let previews = &self.model.previews;
        self.preview_texts.retain(|open, _| previews.contains(open));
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

/// The note under a preview that stopped at the line or byte limit.
fn truncated_note() -> Div {
    div().pt_2().text_color(rgb(color::muted())).child(format!(
        "… the rest is not shown (previews stop at {} lines or {} MiB)",
        crate::model::PREVIEW_MAX_LINES,
        crate::model::PREVIEW_MAX_BYTES / (1024 * 1024)
    ))
}
