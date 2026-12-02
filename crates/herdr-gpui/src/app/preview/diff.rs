//! Unified diffs and patches, coloured like the changes view.
use super::*;
use crate::model::DiffLine;
use gpui::uniform_list;

/// A `.diff` or `.patch` file's text, within the preview limits. Only the
/// rows in view are built, so a long patch costs what a screenful does.
pub(super) fn render(path: &str, text: SharedString, font: Font) -> AnyElement {
    let (lines, truncated) = crate::model::preview_lines(&text);
    let count = lines.len();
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
                count,
                move |range, _, _| {
                    lines[range]
                        .iter()
                        .map(|line| row(&text[line.clone()]))
                        .collect()
                },
            )
            .flex_1(),
        )
        .when(truncated, |this| this.child(truncated_note()))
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
            line.to_owned()
        })
}
