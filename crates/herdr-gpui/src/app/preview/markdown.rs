//! Markdown, rendered from the document's text.
use super::*;

/// `text` within the preview limits.
pub(super) fn render(path: &str, text: &PreviewText) -> AnyElement {
    div()
        .id("markdown-preview")
        .flex_1()
        .p_4()
        .overflow_y_scroll()
        .child(gpui_component::text::TextView::markdown(
            SharedString::from(format!("preview-{path}")),
            text.shown.clone(),
        ))
        .when(text.truncated, |this| {
            this.child(truncated_note(text.limits))
        })
        .into_any_element()
}
