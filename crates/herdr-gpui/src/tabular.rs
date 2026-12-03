//! Delimited text (CSV and TSV) read into rows for the preview's table.
//!
//! Quoting follows RFC 4180: a field in double quotes may hold the
//! delimiter, line breaks and `""` for a quote. Lines may end in LF or CRLF,
//! and a leading byte order mark is dropped.

/// The rows of a delimited file. The first row is the header; rows shorter
/// than the widest one read as empty cells there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub rows: Vec<Vec<String>>,
    /// The widest row's cell count.
    pub columns: usize,
    /// Where each field sits in the text, as `rows` does.
    pub spans: Vec<Vec<Span>>,
    /// Whether the text ended inside a quoted field, so the last row is
    /// unfinished.
    pub unclosed: bool,
}

/// A field's bytes in the text, quotes included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: std::ops::Range<usize>,
    pub quoted: bool,
}

impl Table {
    pub fn cell(&self, row: usize, column: usize) -> &str {
        self.rows
            .get(row)
            .and_then(|cells| cells.get(column))
            .map_or("", String::as_str)
    }

    /// The text edit that sets one cell to `value`: the byte range to replace
    /// and what goes there. Only that field changes; a cell past the end of
    /// a short row adds the delimiters before it. `None` for a row the text
    /// does not have.
    pub fn edit(
        &self,
        row: usize,
        column: usize,
        value: &str,
        delimiter: char,
    ) -> Option<(std::ops::Range<usize>, String)> {
        let spans = self.spans.get(row)?;
        if let Some(span) = spans.get(column) {
            return Some((span.range.clone(), encode(value, delimiter, span.quoted)));
        }
        let end = spans.last()?.range.end;
        let mut text: String = std::iter::repeat_n(delimiter, column + 1 - spans.len()).collect();
        text.push_str(&encode(value, delimiter, false));
        Some((end..end, text))
    }
}

/// A field as it is written: in quotes when it was, or when it holds the
/// delimiter, a quote or a line break.
pub fn encode(value: &str, delimiter: char, quoted: bool) -> String {
    let needs = quoted || value.contains([delimiter, '"', '\n', '\r']);
    if needs {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// Reads `text` as rows of fields split by `delimiter`.
pub fn parse(text: &str, delimiter: char) -> Table {
    let skip = if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let mut rows = Vec::new();
    let mut spans = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut row_spans: Vec<Span> = Vec::new();
    let mut field = String::new();
    let mut field_start = skip;
    let mut field_quoted = false;
    // Whether the current row has begun, so a trailing line break does not
    // add an empty row.
    let mut started = false;
    let mut quoted = false;
    let mut chars = text[skip..]
        .char_indices()
        .map(|(at, c)| (at + skip, c))
        .peekable();
    while let Some((at, c)) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek().map(|&(_, c)| c) == Some('"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() && !field_quoted => {
                quoted = true;
                field_quoted = true;
                started = true;
            }
            c if c == delimiter => {
                row.push(std::mem::take(&mut field));
                row_spans.push(Span {
                    range: field_start..at,
                    quoted: field_quoted,
                });
                field_start = at + c.len_utf8();
                field_quoted = false;
                started = true;
            }
            '\r' if chars.peek().map(|&(_, c)| c) == Some('\n') => {}
            '\n' => {
                let end = if text[..at].ends_with('\r') {
                    at - 1
                } else {
                    at
                };
                row.push(std::mem::take(&mut field));
                row_spans.push(Span {
                    range: field_start..end.max(field_start),
                    quoted: field_quoted,
                });
                rows.push(std::mem::take(&mut row));
                spans.push(std::mem::take(&mut row_spans));
                field_start = at + 1;
                field_quoted = false;
                started = false;
            }
            c => {
                field.push(c);
                started = true;
            }
        }
    }
    if started || !field.is_empty() || !row.is_empty() {
        row.push(field);
        row_spans.push(Span {
            range: field_start..text.len(),
            quoted: field_quoted,
        });
        rows.push(row);
        spans.push(row_spans);
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    Table {
        rows,
        columns,
        spans,
        unclosed: quoted,
    }
}

/// Orders two cells for sorting: numbers first, by value, then the rest as
/// text. Why not text whenever one side is not a number: `2 < 10 < 1a < 2`
/// would go round, and a sort needs one order.
pub fn compare_cells(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(x), Ok(y)) => x.total_cmp(&y),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(table: &Table) -> Vec<Vec<&str>> {
        table
            .rows
            .iter()
            .map(|row| row.iter().map(String::as_str).collect())
            .collect()
    }

    #[test]
    fn splits_plain_rows_and_ignores_a_trailing_line_break() {
        let table = parse("a,b\n1,2\n", ',');
        assert_eq!(rows(&table), [["a", "b"], ["1", "2"]]);
        assert_eq!(table.columns, 2);
    }

    #[test]
    fn reads_quotes_escaped_quotes_and_line_breaks_inside_quotes() {
        let table = parse(
            "name,note\r\n\"Smith, J\",\"said \"\"hi\"\"\nthen left\"\r\n",
            ',',
        );
        assert_eq!(
            rows(&table),
            [
                vec!["name", "note"],
                vec!["Smith, J", "said \"hi\"\nthen left"]
            ]
        );
    }

    #[test]
    fn keeps_empty_cells_and_pads_short_rows() {
        let table = parse("a,b,c\n,,\n1\n", ',');
        assert_eq!(
            rows(&table),
            [vec!["a", "b", "c"], vec!["", "", ""], vec!["1"]]
        );
        assert_eq!(table.columns, 3);
        assert_eq!(table.cell(2, 2), "");
    }

    #[test]
    fn drops_a_byte_order_mark_and_splits_tabs() {
        let table = parse("\u{feff}x\ty\n1\t2", '\t');
        assert_eq!(rows(&table), [["x", "y"], ["1", "2"]]);
    }

    #[test]
    fn an_empty_text_has_no_rows_and_a_last_empty_field_counts() {
        assert_eq!(parse("", ','), Table::default());
        assert_eq!(rows(&parse("a,\n", ',')), [["a", ""]]);
        assert_eq!(rows(&parse("\"\"\n", ',')), [[""]]);
    }

    #[test]
    fn sorts_numbers_as_numbers_and_the_rest_as_text() {
        use std::cmp::Ordering;
        assert_eq!(compare_cells("9", "10"), Ordering::Less);
        assert_eq!(compare_cells("-1.5", " 2"), Ordering::Less);
        assert_eq!(compare_cells("b", "a"), Ordering::Greater);
        assert_eq!(compare_cells("10", "a"), Ordering::Less);
    }

    #[test]
    fn orders_mixed_columns_the_same_way_every_time() {
        let cells = ["2", "10", "1a", "b", "-3", "1.5"];
        for a in cells {
            for b in cells {
                for c in cells {
                    if compare_cells(a, b).is_le() && compare_cells(b, c).is_le() {
                        assert!(compare_cells(a, c).is_le(), "{a} <= {b} <= {c}");
                    }
                }
            }
        }
        let mut sorted = cells.to_vec();
        sorted.sort_by(|a, b| compare_cells(a, b));
        assert_eq!(sorted, ["-3", "1.5", "2", "10", "1a", "b"]);
    }

    fn edited(text: &str, row: usize, column: usize, value: &str) -> String {
        let table = parse(text, ',');
        let (range, replacement) = table.edit(row, column, value, ',').expect("row");
        let mut out = text.to_owned();
        out.replace_range(range, &replacement);
        out
    }

    #[test]
    fn edits_change_only_the_cell_and_keep_the_rest_of_the_text() {
        let text = "\u{feff}a,\"b\"\r\n1,\"x\ny\"\r\n3,4";
        assert_eq!(
            edited(text, 1, 0, "10"),
            "\u{feff}a,\"b\"\r\n10,\"x\ny\"\r\n3,4"
        );
        assert_eq!(edited(text, 1, 1, "z"), "\u{feff}a,\"b\"\r\n1,\"z\"\r\n3,4");
        assert_eq!(
            edited(text, 2, 1, "a,\"q\""),
            "\u{feff}a,\"b\"\r\n1,\"x\ny\"\r\n3,\"a,\"\"q\"\"\""
        );
        assert_eq!(
            edited(text, 0, 0, ""),
            "\u{feff},\"b\"\r\n1,\"x\ny\"\r\n3,4"
        );
        assert_eq!(edited("a,b,c\n1\n", 1, 2, "z"), "a,b,c\n1,,z\n");
        assert_eq!(edited("a,b\n,\n", 1, 1, "v"), "a,b\n,v\n");
        assert!(parse("a\n", ',').edit(5, 0, "x", ',').is_none());
    }

    #[test]
    fn spans_point_at_the_fields_in_the_text() {
        let text = "\u{feff}ab,\"c,d\"\r\n\te";
        let table = parse(text, ',');
        let pieces: Vec<Vec<&str>> = table
            .spans
            .iter()
            .map(|row| row.iter().map(|span| &text[span.range.clone()]).collect())
            .collect();
        assert_eq!(pieces, [vec!["ab", "\"c,d\""], vec!["\te"]]);
    }
}
