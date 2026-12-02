//! Markdown, rendered from the document's text.
use super::*;

pub(super) fn render(path: &str, text: String) -> AnyElement {
    div()
        .id("markdown-preview")
        .flex_1()
        .p_4()
        .overflow_y_scroll()
        .child(gpui_component::text::TextView::markdown(
            SharedString::from(format!("preview-{path}")),
            text,
        ))
        .into_any_element()
}
