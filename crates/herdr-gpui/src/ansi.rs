//! Text with ANSI escapes, as in build and test logs, read into styled
//! spans. Only SGR (colours, bold, italic, underline, inverse) is kept; other
//! control sequences are dropped. A carriage return without a line feed
//! starts the line again, so a progress bar shows its last state.

/// A colour as the escape named it; the palette resolves it when drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    Default,
    /// An xterm 256-colour index (0 to 15 are the terminal's own colours).
    Indexed(u8),
    Rgb(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub foreground: Color,
    pub background: Color,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

pub type Line = Vec<Span>;

/// Columns a span's text takes as drawn, a tab as four.
pub fn columns(text: &str) -> usize {
    text.chars()
        .map(|c| match c {
            '\t' => 4,
            c => unicode_width::UnicodeWidthChar::width(c).unwrap_or(0),
        })
        .sum()
}

/// The index of the line taking the most columns, which sets a row's width
/// in a list that builds only the rows in view; 0 for no lines.
pub fn widest(lines: &[Line]) -> usize {
    lines
        .iter()
        .enumerate()
        .max_by_key(|(index, line)| {
            let width: usize = line.iter().map(|span| columns(&span.text)).sum();
            (width, std::cmp::Reverse(*index))
        })
        .map_or(0, |(index, _)| index)
}

/// `lines` with each kept to its first `max` characters, a longer one
/// ending in an unstyled `…`.
pub fn clip(mut lines: Vec<Line>, max: usize) -> Vec<Line> {
    for line in &mut lines {
        let mut left = max;
        let Some(cut) = line.iter().position(|span| {
            let count = span.text.chars().count();
            let over = count > left;
            if !over {
                left -= count;
            }
            over
        }) else {
            continue;
        };
        line.truncate(cut + 1);
        let span = &mut line[cut];
        if let Some((at, _)) = span.text.char_indices().nth(left) {
            span.text.truncate(at);
        }
        if span.text.is_empty() {
            line.pop();
        }
        line.push(Span {
            text: "…".into(),
            style: Style::default(),
        });
    }
    lines
}

/// Reads `text` into lines of styled spans. The style carries across lines,
/// as it does in a terminal.
pub fn parse(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut line: Line = Vec::new();
    let mut style = Style::default();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    let mut params = String::new();
                    let mut last = None;
                    for c in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            last = Some(c);
                            break;
                        }
                        params.push(c);
                    }
                    if last == Some('m') {
                        apply_sgr(&mut style, &params);
                    }
                }
                // OSC: up to BEL or ST (ESC \).
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\n' => lines.push(std::mem::take(&mut line)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => line.clear(),
            '\u{8}' => {
                if let Some(span) = line.last_mut() {
                    span.text.pop();
                    if span.text.is_empty() {
                        line.pop();
                    }
                }
            }
            '\t' => push(&mut line, style, '\t'),
            c if c.is_control() => {}
            c => push(&mut line, style, c),
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn push(line: &mut Line, style: Style, c: char) {
    match line.last_mut() {
        Some(span) if span.style == style => span.text.push(c),
        _ => line.push(Span {
            text: c.to_string(),
            style,
        }),
    }
}

/// Applies one SGR sequence. `;` separates attributes; `:` joins an
/// attribute's own parameters (`4:3`, `38:2::r:g:b`), which belong to it
/// alone.
fn apply_sgr(style: &mut Style, params: &str) {
    let number = |code: &str| code.parse::<u32>().unwrap_or(0);
    let mut groups = params.split(';');
    while let Some(group) = groups.next() {
        if group.contains(':') {
            let parts: Vec<u32> = group.split(':').map(number).collect();
            apply_colon_group(style, &parts);
            continue;
        }
        let code = number(group);
        let mut codes = std::iter::from_fn(|| groups.next().map(number));
        match code {
            0 => *style = Style::default(),
            1 => style.bold = true,
            2 => style.dim = true,
            3 => style.italic = true,
            4 => style.underline = true,
            7 => style.inverse = true,
            22 => {
                style.bold = false;
                style.dim = false;
            }
            23 => style.italic = false,
            24 => style.underline = false,
            27 => style.inverse = false,
            30..=37 => style.foreground = Color::Indexed((code - 30) as u8),
            39 => style.foreground = Color::Default,
            40..=47 => style.background = Color::Indexed((code - 40) as u8),
            49 => style.background = Color::Default,
            90..=97 => style.foreground = Color::Indexed((code - 90 + 8) as u8),
            100..=107 => style.background = Color::Indexed((code - 100 + 8) as u8),
            38 | 48 => {
                let color = match codes.next() {
                    Some(5) => codes.next().map(indexed),
                    Some(2) => {
                        let mut channel = || codes.next().unwrap_or(0);
                        Some(rgb(channel(), channel(), channel()))
                    }
                    _ => None,
                };
                set_color(style, code, color);
            }
            _ => {}
        }
    }
}

/// One `:`-joined attribute: an underline style, or a colour whose
/// true-colour form may carry a colour-space slot before its channels.
fn apply_colon_group(style: &mut Style, parts: &[u32]) {
    match parts {
        [4, 0, ..] => style.underline = false,
        [4, ..] => style.underline = true,
        [code @ (38 | 48), 5, index, ..] => set_color(style, *code, Some(indexed(*index))),
        [code @ (38 | 48), 2, _, r, g, b, ..] | [code @ (38 | 48), 2, r, g, b] => {
            set_color(style, *code, Some(rgb(*r, *g, *b)));
        }
        [code, ..] => apply_sgr(style, &code.to_string()),
        [] => {}
    }
}

fn indexed(index: u32) -> Color {
    Color::Indexed(index.min(255) as u8)
}

fn rgb(r: u32, g: u32, b: u32) -> Color {
    Color::Rgb((r.min(255) << 16) | (g.min(255) << 8) | b.min(255))
}

fn set_color(style: &mut Style, code: u32, color: Option<Color>) {
    match (code, color) {
        (38, Some(color)) => style.foreground = color,
        (48, Some(color)) => style.background = color,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: &[Line]) -> Vec<Vec<&str>> {
        lines
            .iter()
            .map(|line| line.iter().map(|span| span.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn a_clipped_line_keeps_its_first_characters_across_spans_then_an_ellipsis() {
        let lines = clip(parse("ab\u{1b}[31mcdef\nxy\n"), 3);
        assert_eq!(texts(&lines), [vec!["ab", "c", "…"], vec!["xy"]]);
        assert_eq!(lines[0][1].style.foreground, Color::Indexed(1));
        assert_eq!(lines[0][2].style, Style::default());
    }

    #[test]
    fn the_widest_line_counts_columns_of_every_span_not_bytes_or_spans() {
        let lines = parse("abcdef\n\u{1b}[31m日本\u{1b}[0m語x\n\tz\n");
        assert_eq!(widest(&lines), 1);
        assert_eq!(widest(&parse("a\n\tb\n")), 1);
        assert_eq!(widest(&[]), 0);
    }

    #[test]
    fn splits_spans_by_style_and_carries_style_across_lines() {
        let lines = parse("ok \u{1b}[1;32mPASS\nnext\u{1b}[0m done\n");
        assert_eq!(texts(&lines), [vec!["ok ", "PASS"], vec!["next", " done"]]);
        let pass = lines[0][1].style;
        assert!(pass.bold);
        assert_eq!(pass.foreground, Color::Indexed(2));
        assert_eq!(lines[1][0].style, pass);
        assert_eq!(lines[1][1].style, Style::default());
    }

    #[test]
    fn reads_256_and_true_colours_and_bright_colours() {
        let lines = parse("\u{1b}[38;5;208ma\u{1b}[48;2;1;2;3mb\u{1b}[39;49;91mc");
        assert_eq!(lines[0][0].style.foreground, Color::Indexed(208));
        assert_eq!(lines[0][1].style.background, Color::Rgb(0x010203));
        assert_eq!(lines[0][2].style.foreground, Color::Indexed(9));
        assert_eq!(lines[0][2].style.background, Color::Default);
    }

    #[test]
    fn a_bare_carriage_return_starts_the_line_again() {
        let lines = parse("10%\r50%\r100%\r\ndone\r\n");
        assert_eq!(texts(&lines), [vec!["100%"], vec!["done"]]);
    }

    #[test]
    fn drops_other_sequences_and_controls() {
        let lines = parse("\u{1b}]0;title\u{7}a\u{1b}[2Kb\u{1b}]8;;http://x\u{1b}\\c\u{7}d\u{8}e");
        assert_eq!(texts(&lines), [vec!["abce"]]);
    }

    #[test]
    fn colon_groups_stay_with_their_attribute() {
        let lines = parse("\u{1b}[1;4:3ma\u{1b}[4:0mb");
        assert!(lines[0][0].style.bold && lines[0][0].style.underline);
        assert!(!lines[0][0].style.italic);
        assert!(!lines[0][1].style.underline && lines[0][1].style.bold);
        let lines = parse("\u{1b}[1;38:2::255:0:0ma\u{1b}[48:2:10:20:30mb\u{1b}[38:5:208mc");
        assert_eq!(lines[0][0].style.foreground, Color::Rgb(0xff0000));
        assert!(lines[0][0].style.bold);
        assert_eq!(lines[0][1].style.background, Color::Rgb(0x0a141e));
        assert_eq!(lines[0][2].style.foreground, Color::Indexed(208));
    }
}
