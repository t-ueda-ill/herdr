//! Jupyter notebooks, read only: Markdown cells rendered, code cells
//! highlighted with their prompt, and outputs as text (with ANSI colours),
//! PNG images or a note naming what is not drawn.
use std::sync::Arc;

use super::*;
use crate::ansi::{self, Line};
use crate::notebook::{self, CellKind, Output};
use gpui::{list, ListAlignment, ListOffset, ListState};

pub(in crate::app) struct NotebookView {
    /// The text the notebook was read from, so a change re-reads it.
    source: String,
    parsed: Result<Vec<ShownCell>, String>,
    /// The list's entries, in order.
    items: Vec<Item>,
    /// Where the list is scrolled and the heights it measured. Why kept
    /// across texts: an edit in the editor should not move the preview.
    list: ListState,
    /// Whether cells or outputs past the preview's limits were left out.
    truncated: bool,
}

/// One entry of the notebook's list. Why an output's lines are entries of
/// their own: a single cell can hold a long log, and only the entries in
/// view are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    /// A cell's prompt and text.
    Source { cell: usize },
    /// One line of a text or error output; `first` and `last` pad its block.
    Line {
        cell: usize,
        output: usize,
        line: usize,
        first: bool,
        last: bool,
    },
    /// An image or a note naming what is not drawn.
    Output { cell: usize, output: usize },
}

/// The entries of `cells`, each cell's text before its outputs.
fn items(cells: &[ShownCell]) -> Vec<Item> {
    let mut items = Vec::new();
    for (cell, shown) in cells.iter().enumerate() {
        items.push(Item::Source { cell });
        for (output, shown) in shown.outputs.iter().enumerate() {
            match shown {
                ShownOutput::Lines(lines) | ShownOutput::Error(lines) => {
                    let count = lines.len();
                    items.extend((0..count).map(|line| Item::Line {
                        cell,
                        output,
                        line,
                        first: line == 0,
                        last: line + 1 == count,
                    }));
                }
                ShownOutput::Image(_) | ShownOutput::Note(_) => {
                    items.push(Item::Output { cell, output });
                }
            }
        }
    }
    items
}

/// Gives `list` `count` entries, staying at the entry it was scrolled to,
/// or the last one when that is gone.
fn recount(list: &ListState, count: usize) {
    let top = list.logical_scroll_top();
    list.reset(count);
    list.scroll_to(ListOffset {
        item_ix: top.item_ix.min(count.saturating_sub(1)),
        offset_in_item: top.offset_in_item,
    });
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

/// A cell's text as Markdown, cut at `limits` with a note after it. Why
/// cut: Markdown is laid out whole, not by the rows in view, so a cell of
/// a few MiB would hold the window as a Markdown file of that size does.
fn cell_markdown(
    kind: CellKind,
    language: &str,
    source: &str,
    limits: crate::model::TextLimits,
) -> String {
    let (shown, cut) = crate::model::preview_text(source, limits);
    let mut markdown = match kind {
        CellKind::Markdown => shown.to_owned(),
        CellKind::Code => fenced(language, shown),
        CellKind::Raw => fenced("", shown),
    };
    if cut {
        markdown.push_str(&format!(
            "\n\n*… the rest of this cell is not shown (previews stop at {})*",
            limits.describe()
        ));
    }
    markdown
}

/// The cells a preview draws, and whether any were left out. Why the
/// limits before the outputs are read: reading every output is the cost
/// they bound.
fn shown(text: &str) -> Result<(Vec<ShownCell>, bool), String> {
    let (notebook, truncated) = notebook::within_limits(
        notebook::parse(text)?,
        crate::model::LISTED,
        notebook::MAX_IMAGES,
    );
    let cells = notebook
        .cells
        .into_iter()
        .map(|cell| ShownCell {
            kind: cell.kind,
            markdown: cell_markdown(
                cell.kind,
                &notebook.language,
                &cell.source,
                crate::model::LAID_OUT,
            ),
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
                    Output::Text(text) => ShownOutput::Lines(ansi::clip(
                        ansi::parse(&text),
                        crate::model::ROW_MAX_CHARS,
                    )),
                    Output::Error(text) => ShownOutput::Error(ansi::clip(
                        ansi::parse(&text),
                        crate::model::ROW_MAX_CHARS,
                    )),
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
        let items = parsed.as_deref().map_or_else(|_| Vec::new(), items);
        let list = match self.notebooks.remove(path) {
            Some(view) => {
                recount(&view.list, items.len());
                view.list
            }
            None => ListState::new(items.len(), ListAlignment::Top, px(400.)),
        };
        self.notebooks.insert(
            path.to_owned(),
            NotebookView {
                source,
                parsed,
                items,
                list,
                truncated,
            },
        );
    }

    pub(super) fn render_notebook_preview(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = self.notebooks.get(path) else {
            return div().into_any_element();
        };
        if let Err(error) = &view.parsed {
            return div()
                .p_4()
                .text_color(rgb(color::blocked()))
                .child(format!("the notebook cannot be read: {error}"))
                .into_any_element();
        }
        let key = path.to_owned();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .px_4()
            .child(
                list(
                    view.list.clone(),
                    cx.processor(move |this, index: usize, _, cx| {
                        this.notebook_item(&key, index, cx)
                    }),
                )
                .flex_1(),
            )
            .when(view.truncated, |this| {
                this.child(div().pt_2().text_color(rgb(color::muted())).child(format!(
                    "… the rest is not shown (notebook previews stop at {} or {} images)",
                    crate::model::LISTED.describe(),
                    notebook::MAX_IMAGES
                )))
            })
            .into_any_element()
    }

    /// The list entry `index` of the notebook at `path`.
    fn notebook_item(&self, path: &str, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = self.notebooks.get(path) else {
            return div().into_any_element();
        };
        let (Ok(cells), Some(item)) = (&view.parsed, view.items.get(index)) else {
            return div().into_any_element();
        };
        let terminal = self.terminal.read(cx);
        let palette = terminal.palette();
        match *item {
            Item::Source { cell } => {
                let shown = &cells[cell];
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pt(if cell == 0 { px(16.) } else { px(12.) })
                    .when_some(shown.prompt.clone(), |this, prompt| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(rgb(color::muted()))
                                .child(prompt),
                        )
                    })
                    .child(
                        div()
                            .when(shown.kind != CellKind::Markdown, |this| {
                                this.border_l_2().border_color(rgb(color::border())).pl_2()
                            })
                            .child(gpui_component::text::TextView::markdown(
                                SharedString::from(format!("notebook-{path}-{cell}")),
                                shown.markdown.clone(),
                            )),
                    )
                    .into_any_element()
            }
            Item::Line {
                cell,
                output,
                line,
                first,
                last,
            } => {
                let (ShownOutput::Lines(lines) | ShownOutput::Error(lines)) =
                    &cells[cell].outputs[output]
                else {
                    return div().into_any_element();
                };
                let error = matches!(cells[cell].outputs[output], ShownOutput::Error(_));
                // Why the gap above is padding of an outer div, not a
                // margin: the list measures an entry without its margins,
                // so a margin would overlap the next entry.
                div()
                    .when(first, |this| this.pt_1())
                    .child(
                        div()
                            .when(first, |this| this.pt_1())
                            .when(last, |this| this.pb_1())
                            .px_2()
                            .bg(rgb(palette.background))
                            .font(terminal.font())
                            .text_sm()
                            .overflow_hidden()
                            .when(error, |this| {
                                this.border_l_2().border_color(rgb(color::blocked()))
                            })
                            .child(super::ansi::draw_line(&lines[line], palette)),
                    )
                    .into_any_element()
            }
            Item::Output { cell, output } => match &cells[cell].outputs[output] {
                ShownOutput::Image(image) => div()
                    .pt_1()
                    .child(gpui::img(image.clone()).max_w_full())
                    .into_any_element(),
                ShownOutput::Note(note) => div()
                    .pt_1()
                    .text_xs()
                    .text_color(rgb(color::muted()))
                    .child(format!("[{note}]"))
                    .into_any_element(),
                ShownOutput::Lines(_) | ShownOutput::Error(_) => div().into_any_element(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(outputs: Vec<ShownOutput>) -> ShownCell {
        ShownCell {
            kind: CellKind::Code,
            markdown: String::new(),
            prompt: None,
            outputs,
        }
    }

    #[test]
    fn each_output_line_is_its_own_entry_after_its_cells_text() {
        let cells = [
            cell(vec![
                ShownOutput::Lines(ansi::parse("a\nb\n")),
                ShownOutput::Note("x".into()),
                ShownOutput::Lines(Vec::new()),
            ]),
            cell(vec![ShownOutput::Error(ansi::parse("e\n"))]),
        ];
        let line = |cell, output, line, first, last| Item::Line {
            cell,
            output,
            line,
            first,
            last,
        };
        assert_eq!(
            items(&cells),
            [
                Item::Source { cell: 0 },
                line(0, 0, 0, true, false),
                line(0, 0, 1, false, true),
                Item::Output { cell: 0, output: 1 },
                Item::Source { cell: 1 },
                line(1, 0, 0, true, true),
            ]
        );
    }

    #[test]
    fn a_new_text_keeps_the_entry_scrolled_to_within_the_new_count() {
        let list = ListState::new(10, gpui::ListAlignment::Top, px(200.));
        list.scroll_to(gpui::ListOffset {
            item_ix: 7,
            offset_in_item: px(3.),
        });
        recount(&list, 20);
        assert_eq!(list.logical_scroll_top().item_ix, 7);
        recount(&list, 5);
        assert_eq!(list.item_count(), 5);
        assert_eq!(list.logical_scroll_top().item_ix, 4);
    }

    #[test]
    fn a_cell_past_the_laid_out_limits_is_cut_with_a_note_outside_its_fence() {
        let small = crate::model::TextLimits {
            lines: 2,
            bytes: 100,
        };
        assert_eq!(
            cell_markdown(CellKind::Markdown, "python", "# a\nb", small),
            "# a\nb"
        );
        let cut = cell_markdown(CellKind::Code, "python", "x = 1\ny = 2\nz = 3\n", small);
        assert!(
            cut.starts_with("```python\nx = 1\ny = 2\n\n```\n\n"),
            "{cut}"
        );
        assert!(
            cut.ends_with(
                "*… the rest of this cell is not shown (previews stop at 2 lines or 0 MiB)*"
            ),
            "{cut}"
        );
    }

    #[test]
    fn a_cell_fence_outlasts_every_backtick_run_in_the_source() {
        assert_eq!(fenced("python", "x = 1"), "```python\nx = 1\n```");
        let source = "s = '''\n```\n````\n'''";
        let block = fenced("python", source);
        assert!(block.starts_with("`````python\n"));
        assert!(block.ends_with("\n`````"));
    }
}
