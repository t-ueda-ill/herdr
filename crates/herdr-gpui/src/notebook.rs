//! Jupyter notebooks (`.ipynb`) read for a read-only preview: Markdown and
//! code cells with their text, PNG and error outputs. HTML and script outputs
//! are named, not run.
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notebook {
    /// The kernel's language, for code highlighting.
    pub language: String,
    pub cells: Vec<Cell>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub kind: CellKind,
    pub source: String,
    pub execution_count: Option<u64>,
    pub outputs: Vec<Output>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    Markdown,
    Code,
    Raw,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// Plain text or a stream; may hold ANSI escapes.
    Text(String),
    /// A PNG image's bytes.
    Png(Vec<u8>),
    /// An error with its traceback, which holds ANSI escapes.
    Error(String),
    /// Output of kinds the preview does not draw, by MIME type.
    Unshown(Vec<String>),
}

/// How much of a notebook a preview shows. Why limits: every shown cell
/// and output line is laid out on each frame, and a notebook below the
/// server's read limit can hold tens of thousands of them.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub cells: usize,
    /// Lines of cell text and text output.
    pub lines: usize,
    /// Bytes of cell text and text output.
    pub bytes: usize,
    pub images: usize,
}

pub const PREVIEW_LIMITS: Limits = Limits {
    cells: 1_000,
    lines: crate::model::PREVIEW_MAX_LINES,
    bytes: crate::model::PREVIEW_MAX_BYTES,
    images: 50,
};

/// The cells a preview shows within `limits`, in order, and whether any
/// cell or output was left out. Why the cells after a cut go too: a later
/// cell shown after a gap would read as following the earlier one.
pub fn within_limits(notebook: Notebook, limits: Limits) -> (Notebook, bool) {
    let mut left = limits;
    let mut cells = Vec::new();
    let mut cut = false;
    for mut cell in notebook.cells {
        if cells.len() == limits.cells || !left.take_text(&cell.source) {
            cut = true;
            break;
        }
        let total = cell.outputs.len();
        let kept: Vec<Output> = cell
            .outputs
            .into_iter()
            .take_while(|output| left.take_output(output))
            .collect();
        cut = kept.len() < total;
        cell.outputs = kept;
        cells.push(cell);
        if cut {
            break;
        }
    }
    (
        Notebook {
            language: notebook.language,
            cells,
        },
        cut,
    )
}

impl Limits {
    /// Counts `text` against what is left; false when it does not fit.
    fn take_text(&mut self, text: &str) -> bool {
        let lines = text.lines().count().max(1);
        if lines > self.lines || text.len() > self.bytes {
            return false;
        }
        self.lines -= lines;
        self.bytes -= text.len();
        true
    }

    fn take_output(&mut self, output: &Output) -> bool {
        match output {
            Output::Text(text) | Output::Error(text) => self.take_text(text),
            Output::Png(_) if self.images == 0 => false,
            Output::Png(_) => {
                self.images -= 1;
                true
            }
            Output::Unshown(_) => self.take_text(""),
        }
    }
}

/// Reads a notebook; nbformat 4 is expected.
pub fn parse(text: &str) -> Result<Notebook, String> {
    let root: Value =
        serde_json::from_str(text).map_err(|error| format!("not valid JSON: {error}"))?;
    if root
        .get("nbformat")
        .and_then(Value::as_u64)
        .is_some_and(|v| v < 4)
    {
        return Err("only notebook format 4 is supported".into());
    }
    let metadata = root.get("metadata");
    let language = metadata
        .and_then(|m| {
            m.pointer("/language_info/name")
                .or_else(|| m.pointer("/kernelspec/language"))
        })
        .and_then(Value::as_str)
        .unwrap_or("python")
        .to_owned();
    let cells = root
        .get("cells")
        .and_then(Value::as_array)
        .ok_or("the notebook has no cells list")?
        .iter()
        .map(cell)
        .collect();
    Ok(Notebook { language, cells })
}

/// Text that nbformat stores as a string or a list of lines.
fn joined(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

fn cell(value: &Value) -> Cell {
    let kind = match value.get("cell_type").and_then(Value::as_str) {
        Some("markdown") => CellKind::Markdown,
        Some("code") => CellKind::Code,
        _ => CellKind::Raw,
    };
    let outputs = value
        .get("outputs")
        .and_then(Value::as_array)
        .map(|outputs| outputs.iter().map(output).collect())
        .unwrap_or_default();
    Cell {
        kind,
        source: joined(value.get("source")),
        execution_count: value.get("execution_count").and_then(Value::as_u64),
        outputs,
    }
}

fn output(value: &Value) -> Output {
    match value.get("output_type").and_then(Value::as_str) {
        Some("stream") => Output::Text(joined(value.get("text"))),
        Some("error") => {
            let traceback = value
                .get("traceback")
                .and_then(Value::as_array)
                .map(|lines| {
                    lines
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            if traceback.is_empty() {
                Output::Error(format!(
                    "{}: {}",
                    joined(value.get("ename")),
                    joined(value.get("evalue"))
                ))
            } else {
                Output::Error(traceback)
            }
        }
        _ => {
            let data = value.get("data");
            if let Some(png) = data.and_then(|data| data.get("image/png")) {
                use base64::Engine as _;
                let encoded: String = joined(Some(png)).split_whitespace().collect();
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) {
                    return Output::Png(bytes);
                }
            }
            if let Some(text) = data.and_then(|data| data.get("text/plain")) {
                return Output::Text(joined(Some(text)));
            }
            Output::Unshown(
                data.and_then(Value::as_object)
                    .map(|data| data.keys().cloned().collect())
                    .unwrap_or_default(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(source: &str, outputs: Vec<Output>) -> Cell {
        Cell {
            kind: CellKind::Code,
            source: source.into(),
            execution_count: None,
            outputs,
        }
    }

    fn book(cells: Vec<Cell>) -> Notebook {
        Notebook {
            language: "python".into(),
            cells,
        }
    }

    const SMALL: Limits = Limits {
        cells: 3,
        lines: 10,
        bytes: 1000,
        images: 1,
    };

    #[test]
    fn a_notebook_within_the_limits_is_shown_whole() {
        let whole = book(vec![code("a", vec![Output::Text("1\n2".into())])]);
        assert_eq!(within_limits(whole.clone(), SMALL), (whole, false));
    }

    #[test]
    fn the_preview_stops_at_the_cell_limit() {
        let many = book((0..5).map(|n| code(&n.to_string(), Vec::new())).collect());
        let (shown, cut) = within_limits(many, SMALL);
        assert!(cut);
        assert_eq!(shown.cells.len(), 3);
    }

    #[test]
    fn outputs_past_the_line_limit_are_left_out_with_the_cells_after() {
        let long = Output::Text("x\n".repeat(20));
        let notebook = book(vec![
            code("a", vec![Output::Text("1".into()), long]),
            code("b", Vec::new()),
        ]);
        let (shown, cut) = within_limits(notebook, SMALL);
        assert!(cut);
        assert_eq!(shown.cells.len(), 1);
        assert_eq!(shown.cells[0].outputs, [Output::Text("1".into())]);
    }

    #[test]
    fn images_past_their_limit_are_left_out() {
        let notebook = book(vec![code(
            "a",
            vec![Output::Png(vec![1]), Output::Png(vec![2])],
        )]);
        let (shown, cut) = within_limits(notebook, SMALL);
        assert!(cut);
        assert_eq!(shown.cells[0].outputs, [Output::Png(vec![1])]);
    }

    #[test]
    fn reads_cells_sources_and_outputs() {
        let text = r##"{
          "nbformat": 4, "nbformat_minor": 5,
          "metadata": {"language_info": {"name": "julia"}},
          "cells": [
            {"cell_type": "markdown", "source": ["# Title\n", "text"]},
            {"cell_type": "code", "execution_count": 3, "source": "x = 1",
             "outputs": [
               {"output_type": "stream", "name": "stdout", "text": ["a\n", "b"]},
               {"output_type": "execute_result", "data": {"text/plain": "2", "text/html": "<b>2</b>"}},
               {"output_type": "display_data", "data": {"image/png": "iVBO\nRw0K"}},
               {"output_type": "display_data", "data": {"application/javascript": "x"}},
               {"output_type": "error", "ename": "E", "evalue": "v", "traceback": ["\u001b[31mE\u001b[0m", "line"]}
             ]},
            {"cell_type": "raw", "source": "raw"}
          ]
        }"##;
        let notebook = parse(text).expect("valid");
        assert_eq!(notebook.language, "julia");
        assert_eq!(notebook.cells.len(), 3);
        assert_eq!(notebook.cells[0].kind, CellKind::Markdown);
        assert_eq!(notebook.cells[0].source, "# Title\ntext");
        let code = &notebook.cells[1];
        assert_eq!((code.kind, code.execution_count), (CellKind::Code, Some(3)));
        assert_eq!(
            code.outputs,
            [
                Output::Text("a\nb".into()),
                Output::Text("2".into()),
                Output::Png(vec![0x89, b'P', b'N', b'G', b'\r', b'\n']),
                Output::Unshown(vec!["application/javascript".into()]),
                Output::Error("\u{1b}[31mE\u{1b}[0m\nline".into()),
            ]
        );
        assert_eq!(notebook.cells[2].kind, CellKind::Raw);
    }

    #[test]
    fn refuses_bad_json_and_old_formats() {
        assert!(parse("{").is_err());
        assert!(parse(r#"{"nbformat": 3, "worksheets": []}"#).is_err());
        assert!(parse(r#"{"nbformat": 4}"#).is_err());
        assert_eq!(
            parse(r#"{"nbformat": 4, "cells": []}"#).map(|n| n.language),
            Ok("python".into())
        );
    }
}
