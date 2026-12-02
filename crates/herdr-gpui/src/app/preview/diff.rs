//! Unified diffs and patches, coloured like the changes view.
use super::*;
use crate::model::DiffLine;

/// A `.diff` or `.patch` file's text, within the preview limits.
pub(super) fn render(path: &str, text: &str, font: Font) -> AnyElement {
    let (shown, truncated) = crate::model::preview_text(text);
    div()
        .id(SharedString::from(format!("diff-preview-{path}")))
        .flex_1()
        .flex()
        .flex_col()
        .px_3()
        .py_2()
        .overflow_y_scroll()
        .font(font)
        .text_sm()
        .children(lines(shown))
        .when(truncated, |this| this.child(truncated_note()))
        .into_any_element()
}

/// One row per diff line, coloured by what the line is.
pub(in crate::app) fn lines(text: &str) -> impl Iterator<Item = Div> + '_ {
    text.lines().map(|line| {
        let (fg, bg) = match crate::model::diff_line(line) {
            DiffLine::Added => (color::done(), Some(0x16261c)),
            DiffLine::Removed => (color::blocked(), Some(0x2a1a1a)),
            DiffLine::Hunk => (color::accent(), None),
            DiffLine::Header => (color::muted(), None),
            DiffLine::Context => (color::text(), None),
        };
        div()
            .whitespace_nowrap()
            .text_color(rgb(fg))
            .when_some(bg, |this, bg| this.bg(rgb(bg)))
            .child(if line.is_empty() {
                " ".to_owned()
            } else {
                line.to_owned()
            })
    })
}
