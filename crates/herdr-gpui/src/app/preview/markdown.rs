//! Markdown, rendered from the document's text.
use super::*;

/// `text` within the preview limits.
pub(super) fn render(path: &str, text: SharedString) -> AnyElement {
    let (shown, truncated) = crate::model::preview_text(&text);
    let shown = if truncated {
        SharedString::from(shown.to_owned())
    } else {
        text
    };
    div()
        .id("markdown-preview")
        .flex_1()
        .p_4()
        .overflow_y_scroll()
        .child(gpui_component::text::TextView::markdown(
            SharedString::from(format!("preview-{path}")),
            shown,
        ))
        .when(truncated, |this| this.child(truncated_note()))
        .into_any_element()
}
