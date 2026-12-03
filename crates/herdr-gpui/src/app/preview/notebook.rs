//! Jupyter notebooks, read only: Markdown cells rendered, code cells
//! highlighted with their prompt, and outputs as text (with ANSI colours),
//! PNG images or a note naming what is not drawn.
use std::sync::Arc;

use super::*;
use crate::ansi::{self, Line};
use crate::notebook::{self, CellKind, Output};

pub(in crate::app) struct NotebookView {
    /// The text the notebook was read from, so a change re-reads it.
    source: String,
    parsed: Result<Vec<ShownCell>, String>,
    /// Whether cells or outputs past the preview's limits were left out.
    truncated: bool,
}

struct ShownCell {
    kind: CellKind,
    /// Markdown for the cell: its own text, or a fenced code block.
    markdown: String,
    prompt: Option<String>,
    outputs: Vec<ShownOutput>,
}

enum ShownOutput {
    Lines(Vec<Line>),
    Error(Vec<Line>),
    Image(Arc<gpui::Image>),
    Note(String),
}

/// `source` as a fenced code block whose fence is longer than any run of
/// backticks in it, so a line of backticks in the source stays source.
fn fenced(language: &str, source: &str) -> String {
    let longest = source.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}{language}\n{source}\n{fence}")
}

/// The cells a preview draws, and whether any were left out. Why the
/// limits before the outputs are read: reading every output is the cost
/// they bound.
fn shown(text: &str) -> Result<(Vec<ShownCell>, bool), String> {
    let (notebook, truncated) =
        notebook::within_limits(notebook::parse(text)?, notebook::PREVIEW_LIMITS);
    let cells = notebook
        .cells
        .into_iter()
        .map(|cell| ShownCell {
            kind: cell.kind,
            markdown: match cell.kind {
                CellKind::Markdown => cell.source,
                CellKind::Code => fenced(&notebook.language, &cell.source),
                CellKind::Raw => fenced("", &cell.source),
            },
            prompt: (cell.kind == CellKind::Code).then(|| {
                format!(
                    "In [{}]:",
                    cell.execution_count
                        .map_or_else(|| " ".to_owned(), |count| count.to_string())
                )
            }),
            outputs: cell
                .outputs
                .into_iter()
                .map(|output| match output {
                    Output::Text(text) => ShownOutput::Lines(ansi::parse(&text)),
                    Output::Error(text) => ShownOutput::Error(ansi::parse(&text)),
                    Output::Png(bytes) => ShownOutput::Image(Arc::new(gpui::Image::from_bytes(
                        gpui::ImageFormat::Png,
                        bytes,
                    ))),
                    Output::Unshown(kinds) => ShownOutput::Note(if kinds.is_empty() {
                        "output not shown".to_owned()
                    } else {
                        format!("{} output not shown", kinds.join(", "))
                    }),
                })
                .collect(),
        })
        .collect();
    Ok((cells, truncated))
}

impl HerdrApp {
    pub(in crate::app) fn sync_notebook(&mut self, path: &str) {
        let open = &self.model.previews;
        self.notebooks.retain(|shown, _| open.contains(shown));
        let source = super::preview_source(&self.model, path);
        if self
            .notebooks
            .get(path)
            .is_some_and(|view| view.source == source)
        {
            return;
        }
        let source = source.to_owned();
        let (parsed, truncated) = match shown(&source) {
            Ok((cells, truncated)) => (Ok(cells), truncated),
            Err(error) => (Err(error), false),
        };
        self.notebooks.insert(
            path.to_owned(),
            NotebookView {
                source,
                parsed,
                truncated,
            },
        );
    }

    pub(super) fn render_notebook_preview(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = self.notebooks.get(path) else {
            return div().into_any_element();
        };
        let cells = match &view.parsed {
            Ok(cells) => cells,
            Err(error) => {
                return div()
                    .p_4()
                    .text_color(rgb(color::blocked()))
                    .child(format!("the notebook cannot be read: {error}"))
                    .into_any_element()
            }
        };
        let terminal = self.terminal.read(cx);
        let palette = terminal.palette();
        let font = terminal.font();
        div()
            .id(SharedString::from(format!("notebook-preview-{path}")))
            .flex_1()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .overflow_y_scroll()
            .children(cells.iter().enumerate().map(|(index, cell)| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when_some(cell.prompt.clone(), |this, prompt| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(rgb(color::muted()))
                                .child(prompt),
                        )
                    })
                    .child(
                        div()
                            .when(cell.kind != CellKind::Markdown, |this| {
                                this.border_l_2().border_color(rgb(color::border())).pl_2()
                            })
                            .child(gpui_component::text::TextView::markdown(
                                SharedString::from(format!("notebook-{path}-{index}")),
                                cell.markdown.clone(),
                            )),
                    )
                    .children(cell.outputs.iter().map(|output| {
                        match output {
                            ShownOutput::Lines(lines) | ShownOutput::Error(lines) => div()
                                .flex()
                                .flex_col()
                                .px_2()
                                .py_1()
                                .bg(rgb(palette.background))
                                .font(font.clone())
                                .text_sm()
                                .overflow_hidden()
                                .when(matches!(output, ShownOutput::Error(_)), |this| {
                                    this.border_l_2().border_color(rgb(color::blocked()))
                                })
                                .children(super::ansi::draw_lines(lines, palette)),
                            ShownOutput::Image(image) => {
                                div().child(gpui::img(image.clone()).max_w_full())
                            }
                            ShownOutput::Note(note) => div()
                                .text_xs()
                                .text_color(rgb(color::muted()))
                                .child(format!("[{note}]")),
                        }
                    }))
            }))
            .when(view.truncated, |this| {
                let limits = notebook::PREVIEW_LIMITS;
                this.child(div().text_color(rgb(color::muted())).child(format!(
                    "… the rest is not shown (notebook previews stop at {} cells, {} lines, {} MiB of text or {} images)",
                    limits.cells,
                    limits.lines,
                    limits.bytes / (1024 * 1024),
                    limits.images
                )))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_fence_outlasts_every_backtick_run_in_the_source() {
        assert_eq!(fenced("python", "x = 1"), "```python\nx = 1\n```");
        let source = "s = '''\n```\n````\n'''";
        let block = fenced("python", source);
        assert!(block.starts_with("`````python\n"));
        assert!(block.ends_with("\n`````"));
    }
}
