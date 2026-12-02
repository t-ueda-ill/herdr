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
}

impl Table {
    pub fn cell(&self, row: usize, column: usize) -> &str {
        self.rows
            .get(row)
            .and_then(|cells| cells.get(column))
            .map_or("", String::as_str)
    }
}

/// Reads `text` as rows of fields split by `delimiter`.
pub fn parse(text: &str, delimiter: char) -> Table {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    // Whether the current row has begun, so a trailing line break does not
    // add an empty row.
    let mut started = false;
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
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
            '"' if field.is_empty() => {
                quoted = true;
                started = true;
            }
            c if c == delimiter => {
                row.push(std::mem::take(&mut field));
                started = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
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
        rows.push(row);
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    Table { rows, columns }
}

/// Orders two cells for sorting: as numbers when both read as one, else as
/// text.
pub fn compare_cells(a: &str, b: &str) -> std::cmp::Ordering {
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(x), Ok(y)) => x.total_cmp(&y),
        _ => a.cmp(b),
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
}
