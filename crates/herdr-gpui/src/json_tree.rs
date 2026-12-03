//! JSON and JSON Lines read into a tree the preview can fold. Numbers keep
//! their text as written, so large integers and long fractions are not
//! rounded.
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Json {
    Null,
    Bool(bool),
    /// The number as written.
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

/// Where and why a text is not JSON. `line` and `column` count from 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

/// What a JSON preview shows: one value, or for JSON Lines one per line
/// with the line it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Document {
    Value(Json),
    Lines(Vec<(usize, Json)>),
}

/// Reads one JSON value.
pub fn parse(text: &str) -> Result<Json, JsonError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // serde_json checks the text and places any error; the reader below then
    // only builds the tree, keeping numbers as written.
    if let Err(error) = serde_json::from_str::<serde::de::IgnoredAny>(text) {
        return Err(JsonError {
            line: error.line().max(1),
            column: error.column().max(1),
            message: error.to_string(),
        });
    }
    let mut reader = Reader {
        text,
        at: 0,
        depth: 0,
        too_deep: None,
    };
    let value = reader.value();
    if let Some(at) = reader.too_deep {
        let before = &text[..at];
        let line_start = before.rfind('\n').map_or(0, |index| index + 1);
        return Err(JsonError {
            line: before.matches('\n').count() + 1,
            column: before[line_start..].chars().count() + 1,
            message: format!("nested deeper than {MAX_DEPTH} levels"),
        });
    }
    value.ok_or_else(|| JsonError {
        line: 1,
        column: 1,
        message: "cannot read the value".into(),
    })
}

/// How deep arrays and objects may nest. Why bounded: the tree is built,
/// shown and dropped by recursion on the GUI thread, and a small file of
/// brackets could otherwise overflow its stack. serde_json's own limit.
pub const MAX_DEPTH: usize = 128;

/// Reads JSON Lines: one value per non-blank line. The first bad line is the
/// error, placed on the file's line.
pub fn parse_lines(text: &str) -> Result<Document, JsonError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut values = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match parse(line) {
            Ok(value) => values.push((index + 1, value)),
            Err(error) => {
                return Err(JsonError {
                    line: index + 1,
                    ..error
                })
            }
        }
    }
    Ok(Document::Lines(values))
}

/// The byte offset of a 1-based line and column in `text`, kept inside the
/// text and on a character boundary.
pub fn offset_of(text: &str, line: usize, column: usize) -> usize {
    let start = text
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(str::len)
        .sum::<usize>()
        .min(text.len());
    let line_end = text[start..]
        .find('\n')
        .map_or(text.len(), |end| start + end);
    let mut at = (start + column.saturating_sub(1)).min(line_end);
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
    /// Where the first container past `MAX_DEPTH` opens.
    too_deep: Option<usize>,
}

impl Reader<'_> {
    fn skip_space(&mut self) {
        let rest = &self.text[self.at..];
        self.at += rest.len() - rest.trim_start_matches([' ', '\t', '\n', '\r']).len();
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn eat(&mut self, byte: u8) -> Option<()> {
        self.skip_space();
        (self.peek() == Some(byte)).then(|| self.at += 1)
    }

    fn value(&mut self) -> Option<Json> {
        self.skip_space();
        if matches!(self.peek(), Some(b'{' | b'[')) {
            if self.depth == MAX_DEPTH {
                self.too_deep = Some(self.at);
                return None;
            }
            self.depth += 1;
            let value = self.container();
            self.depth -= 1;
            return value;
        }
        self.scalar()
    }

    fn container(&mut self) -> Option<Json> {
        match self.peek()? {
            b'{' => {
                self.at += 1;
                let mut members = Vec::new();
                if self.eat(b'}').is_some() {
                    return Some(Json::Object(members));
                }
                loop {
                    self.skip_space();
                    let key = self.string()?;
                    self.eat(b':')?;
                    members.push((key, self.value()?));
                    if self.eat(b',').is_none() {
                        self.eat(b'}')?;
                        return Some(Json::Object(members));
                    }
                }
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                if self.eat(b']').is_some() {
                    return Some(Json::Array(items));
                }
                loop {
                    items.push(self.value()?);
                    if self.eat(b',').is_none() {
                        self.eat(b']')?;
                        return Some(Json::Array(items));
                    }
                }
            }
            _ => None,
        }
    }

    fn scalar(&mut self) -> Option<Json> {
        match self.peek()? {
            b'"' => self.string().map(Json::String),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'n' => self.word("null", Json::Null),
            _ => {
                let rest = &self.text[self.at..];
                let len = rest
                    .find(|c: char| !(c.is_ascii_digit() || "+-.eE".contains(c)))
                    .unwrap_or(rest.len());
                self.at += len;
                (len > 0).then(|| Json::Number(rest[..len].to_owned()))
            }
        }
    }

    fn word(&mut self, word: &str, value: Json) -> Option<Json> {
        self.text[self.at..].starts_with(word).then(|| {
            self.at += word.len();
            value
        })
    }

    /// A string at the reader, its escapes decoded by serde_json.
    fn string(&mut self) -> Option<String> {
        let rest = &self.text[self.at..];
        let bytes = rest.as_bytes();
        if bytes.first() != Some(&b'"') {
            return None;
        }
        let mut end = 1;
        while end < bytes.len() {
            match bytes[end] {
                b'\\' => end += 2,
                b'"' => break,
                _ => end += 1,
            }
        }
        let literal = rest.get(..=end)?;
        self.at += literal.len();
        serde_json::from_str(literal).ok()
    }
}

/// One line of the folded tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The node's path, such as `/items/0`, used to fold it.
    pub id: String,
    pub depth: usize,
    /// The member name or index, or the source line for JSON Lines.
    pub label: Option<String>,
    pub kind: RowKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// An object or array: `open` with its brace, or folded with a count.
    Container {
        array: bool,
        len: usize,
        open: bool,
    },
    /// The closing brace of an open container.
    Close {
        array: bool,
    },
    Null,
    Bool(bool),
    Number(String),
    String(String),
}

/// `text` within the characters a row draws. Why before formatting: the
/// row that sets the list's width is built on every frame, even off screen.
pub fn clip(text: &str) -> std::borrow::Cow<'_, str> {
    crate::model::clip_row(text, crate::model::ROW_MAX_CHARS)
}

/// A row's fold marker and value as drawn, long ones clipped.
pub fn text(kind: &RowKind) -> (&'static str, String) {
    match kind {
        RowKind::Container { array, len, open } => {
            let (left, right) = if *array { ("[", "]") } else { ("{", "}") };
            if *open {
                ("▾ ", left.to_owned())
            } else if *len == 0 {
                ("  ", format!("{left}{right}"))
            } else {
                ("▸ ", format!("{left} {len} {right}"))
            }
        }
        RowKind::Close { array } => ("  ", if *array { "]" } else { "}" }.to_owned()),
        RowKind::Null => ("  ", "null".to_owned()),
        RowKind::Bool(value) => ("  ", value.to_string()),
        RowKind::Number(value) => ("  ", clip(value).into_owned()),
        RowKind::String(value) => ("  ", format!("{:?}", clip(value))),
    }
}

/// The index of the row taking the most columns, its indent counted as two
/// a level, which sets a row's width in a list that builds only the rows in
/// view; 0 for no rows.
pub fn widest(rows: &[Row]) -> usize {
    let columns = |row: &Row| {
        let (marker, value) = text(&row.kind);
        let label = row.label.as_deref().map_or(0, |label| {
            unicode_width::UnicodeWidthStr::width(clip(label).as_ref()) + 2
        });
        2 * row.depth + marker.len() + label + unicode_width::UnicodeWidthStr::width(value.as_str())
    };
    rows.iter()
        .enumerate()
        .max_by_key(|(index, row)| (columns(row), std::cmp::Reverse(*index)))
        .map_or(0, |(index, _)| index)
}

/// Whether a node shows open: the first two levels are, unless toggled.
pub fn is_open(id: &str, depth: usize, toggled: &HashSet<String>) -> bool {
    (depth < 2) != toggled.contains(id)
}

/// The rows of `document` with folds applied, at most `limit` of them, and
/// whether more were left out.
pub fn rows(document: &Document, toggled: &HashSet<String>, limit: usize) -> (Vec<Row>, bool) {
    let mut out = Rows {
        rows: Vec::new(),
        limit,
        toggled,
    };
    let complete = match document {
        Document::Value(value) => out.push(value, String::new(), 0, None),
        Document::Lines(values) => values.iter().all(|(line, value)| {
            out.push(value, format!("/{line}"), 0, Some(format!("line {line}")))
        }),
    };
    (out.rows, !complete)
}

struct Rows<'a> {
    rows: Vec<Row>,
    limit: usize,
    toggled: &'a HashSet<String>,
}

impl Rows<'_> {
    /// Adds a node and, when open, its children; false once the limit is hit.
    fn push(&mut self, value: &Json, id: String, depth: usize, label: Option<String>) -> bool {
        if self.rows.len() >= self.limit {
            return false;
        }
        let kind = match value {
            Json::Null => RowKind::Null,
            Json::Bool(value) => RowKind::Bool(*value),
            Json::Number(value) => RowKind::Number(value.clone()),
            Json::String(value) => RowKind::String(value.clone()),
            Json::Array(items) => {
                return self.container(id, depth, label, true, items.len(), |rows, id, depth| {
                    items.iter().enumerate().all(|(index, item)| {
                        rows.push(
                            item,
                            format!("{id}/{index}"),
                            depth,
                            Some(index.to_string()),
                        )
                    })
                })
            }
            Json::Object(members) => {
                return self.container(id, depth, label, false, members.len(), |rows, id, depth| {
                    members.iter().all(|(key, item)| {
                        rows.push(
                            item,
                            format!("{id}/{}", key.replace('~', "~0").replace('/', "~1")),
                            depth,
                            Some(key.clone()),
                        )
                    })
                })
            }
        };
        self.rows.push(Row {
            id,
            depth,
            label,
            kind,
        });
        true
    }

    fn container(
        &mut self,
        id: String,
        depth: usize,
        label: Option<String>,
        array: bool,
        len: usize,
        children: impl FnOnce(&mut Self, &str, usize) -> bool,
    ) -> bool {
        let open = len > 0 && is_open(&id, depth, self.toggled);
        self.rows.push(Row {
            id: id.clone(),
            depth,
            label,
            kind: RowKind::Container { array, len, open },
        });
        if !open {
            return true;
        }
        if !children(self, &id, depth + 1) {
            return false;
        }
        if self.rows.len() >= self.limit {
            return false;
        }
        self.rows.push(Row {
            // Why `~close`: an escaped key never holds `~` before a letter,
            // so no member's id can be this.
            id: format!("{id}~close"),
            depth,
            label: None,
            kind: RowKind::Close { array },
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_reads_as_its_marker_and_value() {
        let (rows, _) = rows(
            &Document::Value(parse(r#"{"a": [1], "b": {}, "c": "x"}"#).unwrap()),
            &HashSet::from(["/a".to_owned()]),
            100,
        );
        let texts: Vec<_> = rows.iter().map(|row| text(&row.kind)).collect();
        assert_eq!(
            texts,
            [
                ("▾ ", "{".to_owned()),
                ("▸ ", "[ 1 ]".to_owned()),
                ("  ", "{}".to_owned()),
                ("  ", "\"x\"".to_owned()),
                ("  ", "}".to_owned()),
            ]
        );
    }

    #[test]
    fn a_long_value_or_label_is_clipped_before_it_is_drawn_or_measured() {
        let long = "x".repeat(crate::model::ROW_MAX_CHARS * 2);
        let (_, value) = text(&RowKind::String(long.clone()));
        assert_eq!(value.chars().count(), crate::model::ROW_MAX_CHARS + 3);
        assert!(value.ends_with("…\""));
        let (_, value) = text(&RowKind::Number(long.clone()));
        assert_eq!(value.chars().count(), crate::model::ROW_MAX_CHARS + 1);
        let document = Document::Value(
            parse(&format!(
                r#"{{"{long}": 1, "b": "{}"}}"#,
                "日".repeat(9_000)
            ))
            .unwrap(),
        );
        let (rows, _) = rows(&document, &HashSet::new(), 100);
        assert_eq!(rows[widest(&rows)].label.as_deref(), Some("b"));
    }

    #[test]
    fn the_widest_row_counts_its_indent_label_and_value() {
        let document =
            Document::Value(parse(r#"{"long_name": 1, "b": {"c": "日本語日本語"}}"#).unwrap());
        let (rows, _) = rows(&document, &HashSet::new(), 100);
        assert_eq!(rows[widest(&rows)].label.as_deref(), Some("c"));
        assert_eq!(widest(&[]), 0);
    }

    #[test]
    fn keeps_numbers_as_written_and_decodes_strings() {
        let value = parse(r#"{"big": 12345678901234567890, "f": 1.50e3, "s": "a\"é", "n": null, "t": [true, false]}"#)
            .expect("valid");
        assert_eq!(
            value,
            Json::Object(vec![
                ("big".into(), Json::Number("12345678901234567890".into())),
                ("f".into(), Json::Number("1.50e3".into())),
                ("s".into(), Json::String("a\"é".into())),
                ("n".into(), Json::Null),
                (
                    "t".into(),
                    Json::Array(vec![Json::Bool(true), Json::Bool(false)])
                ),
            ])
        );
    }

    #[test]
    fn places_errors_by_line_and_column() {
        let error = parse("{\n  \"a\": 1,\n  \"b\": ]\n}").expect_err("invalid");
        assert_eq!((error.line, error.column), (3, 8));
        let error = parse_lines("{\"a\":1}\n\n{\"b\":}\n").expect_err("invalid");
        assert_eq!(error.line, 3);
    }

    #[test]
    fn refuses_nesting_deeper_than_the_limit_where_it_goes_too_deep() {
        let deep = format!("{}{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH));
        assert!(parse(&deep).is_ok());
        let text = format!(
            "{{\"a\":\n{}{}}}",
            "[".repeat(MAX_DEPTH),
            "]".repeat(MAX_DEPTH)
        );
        let error = parse(&text).expect_err("too deep");
        assert_eq!((error.line, error.column), (2, MAX_DEPTH));
        assert!(error.message.contains("nested"), "{}", error.message);
        let error = parse(&format!("{}{}", "[".repeat(100_000), "]".repeat(100_000)))
            .expect_err("too deep");
        assert!(error.message.contains("nested"), "{}", error.message);
    }

    #[test]
    fn reads_json_lines_skipping_blank_lines() {
        let document = parse_lines("1\n\n\"x\"\r\n").expect("valid");
        assert_eq!(
            document,
            Document::Lines(vec![
                (1, Json::Number("1".into())),
                (3, Json::String("x".into()))
            ])
        );
    }

    #[test]
    fn offsets_stay_in_the_text_and_on_char_boundaries() {
        let text = "ab\né🙂x\n";
        assert_eq!(offset_of(text, 1, 2), 1);
        assert_eq!(offset_of(text, 2, 1), 3);
        assert_eq!(offset_of(text, 2, 4), 5);
        assert_eq!(offset_of(text, 2, 99), 10);
        assert_eq!(offset_of(text, 9, 1), text.len());
    }

    #[test]
    fn folds_below_two_levels_and_toggles_by_id() {
        let document = Document::Value(parse(r#"{"a": {"b": {"c": 1}}, "e": []}"#).expect("valid"));
        let (rows_shown, cut) = rows(&document, &HashSet::new(), 100);
        assert!(!cut);
        let ids: Vec<_> = rows_shown.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["", "/a", "/a/b", "/a~close", "/e", "~close"]);
        assert!(matches!(
            rows_shown[2].kind,
            RowKind::Container {
                open: false,
                len: 1,
                ..
            }
        ));
        assert_eq!(rows_shown[3].kind, RowKind::Close { array: false });
        let toggled = HashSet::from(["/a/b".to_owned(), "/a".to_owned()]);
        let (rows_shown, _) = rows(&document, &toggled, 100);
        assert_eq!(rows_shown.len(), 4);
        let (rows_shown, cut) = rows(&document, &HashSet::new(), 3);
        assert!(cut);
        assert_eq!(rows_shown.len(), 3);
    }

    #[test]
    fn keys_keep_distinct_ids_whatever_they_contain() {
        let document =
            Document::Value(parse(r#"{"a/b": [1], "a~1b": [2], "~close": [3]}"#).expect("valid"));
        let (rows_shown, _) = rows(&document, &HashSet::new(), 100);
        let ids: HashSet<_> = rows_shown.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids.len(), rows_shown.len());
        assert!(ids.contains("/a~1b") && ids.contains("/a~01b") && ids.contains("/~0close"));
    }
}
