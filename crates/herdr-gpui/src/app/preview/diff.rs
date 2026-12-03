//! Unified diffs and patches, coloured like the changes view.
use super::*;
use crate::model::DiffLine;
use gpui::{uniform_list, ListHorizontalSizingBehavior};

/// A `.diff` or `.patch` file's text, within the preview limits. Only the
/// rows in view are built, so a long patch costs what a screenful does, and
/// rows as wide as the widest line scroll sideways rather than being cut.
pub(super) fn render(path: &str, text: &PreviewText, font: Font) -> AnyElement {
    let shown = text.shown.clone();
    let lines = text.lines.clone();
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
                SharedString::from(format!("diff-preview-{path}")),
                lines.len(),
                move |range, _, _| {
                    lines[range]
                        .iter()
                        .map(|line| row(&shown[line.clone()]))
                        .collect()
                },
            )
            .with_width_from_item(Some(text.widest))
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .flex_1(),
        )
        .when(text.truncated, |this| {
            this.child(truncated_note(text.limits))
        })
        .into_any_element()
}

/// One row per diff line, coloured by what the line is.
pub(in crate::app) fn lines(text: &str) -> impl Iterator<Item = Div> + '_ {
    text.lines().map(row)
}

fn row(line: &str) -> Div {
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
            crate::model::clip_row(line, crate::model::ROW_MAX_CHARS).into_owned()
        })
}
