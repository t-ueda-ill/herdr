//! The editor's preview tab: a header, then the body drawn by the module for
//! the file's [`PreviewKind`].
use super::*;
use crate::model::PreviewKind;
use gpui::{Div, Font};

pub(super) mod diff;
mod image;
mod markdown;

impl HerdrApp {
    /// A preview tab. Text kinds draw the text the document holds now, so
    /// edits show before they are saved; images draw their bytes.
    pub(super) fn render_preview(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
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
            Some(PreviewKind::Diff) => diff::render(
                path,
                self.preview_source(path, cx),
                self.terminal.read(cx).font(),
            ),
            // Why not an error: no tab opens for HTML or unknown kinds, and
            // drawing the source keeps the match total without a dead branch.
            Some(PreviewKind::Markdown | PreviewKind::Html) | None => {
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

    /// The text a text preview draws: the editor's, with unsaved edits, or
    /// the document's when no editor is open. The editor's is shared, not
    /// copied, since this runs on every frame.
    fn preview_source(&self, path: &str, cx: &App) -> SharedString {
        self.editors
            .get(path)
            .map(|editor| editor.read(cx).value())
            .or_else(|| {
                self.model
                    .document(path)
                    .map(|document| SharedString::from(document.text.clone()))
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
