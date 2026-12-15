//! Terminal cells as the window draws them: the packed colors and style
//! bits of the pane surface decoded into RGB and flags, and rows grouped
//! into runs of one style so a row is drawn as a few text spans.

use herdr::protocol::{CellData, FrameData};

/// An RGB color, `0xRRGGBB`.
pub type Rgb = u32;

/// The colors a cell without its own falls back to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    /// The 16 ANSI colors, black to bright white.
    pub ansi: [Rgb; 16],
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            foreground: 0xd6dde8,
            background: 0x18202b,
            ansi: [
                0x1d2430, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf,
                0x5c6370, 0xff7a85, 0xb5e890, 0xffd68a, 0x82c4ff, 0xde9bf0, 0x7fd8e3, 0xffffff,
            ],
        }
    }
}

/// Style bits as the wire carries them (ratatui's modifier layout).
pub const BOLD: u16 = 1;
pub const DIM: u16 = 1 << 1;
pub const ITALIC: u16 = 1 << 2;
pub const UNDERLINED: u16 = 1 << 3;
pub const REVERSED: u16 = 1 << 6;
pub const HIDDEN: u16 = 1 << 7;
pub const CROSSED_OUT: u16 = 1 << 8;

/// The xterm 256-color table entry `index`.
pub fn indexed(index: u8, palette: &Palette) -> Rgb {
    match index {
        0..=15 => palette.ansi[usize::from(index)],
        16..=231 => {
            let value = index - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + u32::from(v) * 40 };
            (level(value / 36) << 16) | (level((value / 6) % 6) << 8) | level(value % 6)
        }
        232..=255 => {
            let gray = 8 + u32::from(index - 232) * 10;
            (gray << 16) | (gray << 8) | gray
        }
    }
}

/// Decodes a packed wire color; `None` is the default color.
pub fn color(value: u32, palette: &Palette) -> Option<Rgb> {
    match value >> 24 {
        0x00 => match value & 0xff {
            0x00 => None,
            // Black, Red .. White in the order the wire numbers them: the 8
            // normal colors, then gray, dark gray and the bright ones.
            named @ 0x01..=0x07 => Some(palette.ansi[(named - 1) as usize]),
            0x08 => Some(palette.ansi[7]),
            0x09 => Some(palette.ansi[8]),
            bright @ 0x0a..=0x10 => Some(palette.ansi[(bright - 0x0a + 9) as usize]),
            _ => None,
        },
        0x01 => Some(indexed((value & 0xff) as u8, palette)),
        0x02 => Some(value & 0x00ff_ffff),
        _ => None,
    }
}

/// One run of cells in a row that share a style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub column: u16,
    pub width: u16,
    pub text: String,
    pub foreground: Rgb,
    /// `None` keeps the surface background.
    pub background: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
}

fn style_of(cell: &CellData, palette: &Palette) -> (Rgb, Option<Rgb>, u16) {
    let mut foreground = color(cell.fg, palette).unwrap_or(palette.foreground);
    let mut background = color(cell.bg, palette);
    if cell.modifier & REVERSED != 0 {
        let swapped = background.unwrap_or(palette.background);
        background = Some(foreground);
        foreground = swapped;
    }
    if cell.modifier & DIM != 0 {
        foreground = blend(foreground, background.unwrap_or(palette.background));
    }
    if cell.modifier & HIDDEN != 0 {
        foreground = background.unwrap_or(palette.background);
    }
    (foreground, background, cell.modifier)
}

/// Whether `cell`, after the wide character `wide`, is its second half.
fn is_other_half(wide: &CellData, cell: &CellData) -> bool {
    match cell.symbol.as_str() {
        "" => true,
        // Why not after an emoji with its presentation selector: the
        // terminal gives `⚠️` one cell unless grapheme clustering is on, so
        // the blank after it is a cell of its own. With clustering on, a
        // server that sends the other half as " " gets the emoji drawn in
        // one cell, a smaller fault than eating a real cell.
        " " if wide.symbol.contains('\u{fe0f}') => false,
        " " => true,
        _ => false,
    }
}

fn blend(a: Rgb, b: Rgb) -> Rgb {
    let mix = |shift: u32| (((a >> shift) & 0xff) + ((b >> shift) & 0xff)) / 2;
    (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

/// Row `row` of `frame` as style runs. Cells marked `skip` belong to the
/// wide character before them and add no text.
pub fn row_runs(frame: &FrameData, row: u16, palette: &Palette) -> Vec<Run> {
    let width = usize::from(frame.width);
    let start = usize::from(row) * width;
    let Some(cells) = frame.cells.get(start..start + width) else {
        return Vec::new();
    };
    let mut runs: Vec<Run> = Vec::new();
    // Why a cell after a wide character is its other half even without the
    // skip mark, and even as a blank: a terminal always gives a wide
    // character two cells, and a 0.9.517 server sends the second as " ".
    // Taken as its own cell, it squeezes the character into one.
    let mut before: Option<&CellData> = None;
    for (column, cell) in cells.iter().enumerate() {
        let tail = before.is_some_and(|wide| is_other_half(wide, cell));
        if cell.skip || tail {
            before = None;
            if let Some(last) = runs.last_mut() {
                last.width += 1;
            }
            continue;
        }
        before = (unicode_width::UnicodeWidthStr::width(cell.symbol.as_str()) > 1).then_some(cell);
        let (foreground, background, modifier) = style_of(cell, palette);
        let symbol = if cell.symbol.is_empty() {
            " "
        } else {
            cell.symbol.as_str()
        };
        // Why text outside ASCII stands alone: the window's fonts give it
        // advances that need not match the cells, and a shaped run would
        // push everything after it off the grid.
        let alone = |text: &str| !text.is_ascii();
        let same = !alone(symbol)
            && runs.last().is_some_and(|last| {
                !alone(&last.text)
                    && last.foreground == foreground
                    && last.background == background
                    && last.bold == (modifier & BOLD != 0)
                    && last.italic == (modifier & ITALIC != 0)
                    && last.underline == (modifier & UNDERLINED != 0)
                    && last.strikethrough == (modifier & CROSSED_OUT != 0)
            });
        if same {
            let last = runs.last_mut().expect("checked above");
            last.text.push_str(symbol);
            last.width += 1;
        } else {
            runs.push(Run {
                column: column as u16,
                width: 1,
                text: symbol.to_owned(),
                foreground,
                background,
                bold: modifier & BOLD != 0,
                italic: modifier & ITALIC != 0,
                underline: modifier & UNDERLINED != 0,
                strikethrough: modifier & CROSSED_OUT != 0,
            });
        }
    }
    runs
}

/// A stretch of cells sharing one background colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub column: u16,
    pub width: u16,
    pub color: Rgb,
}

/// The backgrounds of `runs`, one span for each stretch of a colour. Why
/// not one per run: a character outside ASCII is a run of its own, and
/// boxes edge to edge at fractional pixels leave a faint seam between them.
pub fn background_spans(runs: &[Run]) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for run in runs {
        let Some(color) = run.background else {
            continue;
        };
        match spans.last_mut() {
            Some(last) if last.color == color && last.column + last.width == run.column => {
                last.width += run.width;
            }
            _ => spans.push(Span {
                column: run.column,
                width: run.width,
                color,
            }),
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(symbol: &str, fg: u32, bg: u32, modifier: u16) -> CellData {
        CellData {
            symbol: symbol.into(),
            fg,
            bg,
            modifier,
            skip: false,
            hyperlink: None,
        }
    }

    #[test]
    fn packed_colors_decode_to_rgb() {
        let palette = Palette::default();
        assert_eq!(color(0, &palette), None);
        assert_eq!(color(0x02_12_34_56, &palette), Some(0x123456));
        assert_eq!(color(0x00_00_00_02, &palette), Some(palette.ansi[1]), "red");
        assert_eq!(
            color(0x00_00_00_10, &palette),
            Some(palette.ansi[15]),
            "white"
        );
        assert_eq!(
            color(0x01_00_00_10, &palette),
            Some(0x000000),
            "cube origin"
        );
        assert_eq!(color(0x01_00_00_e7, &palette), Some(0xffffff), "cube end");
        assert_eq!(color(0x01_00_00_ff, &palette), Some(0xeeeeee), "last gray");
    }

    #[test]
    fn a_row_groups_cells_of_one_style() {
        let frame = FrameData {
            cells: vec![
                cell("a", 0, 0, 0),
                cell("b", 0, 0, 0),
                cell("c", 0x02_ff_00_00, 0, BOLD),
                cell("d", 0, 0, 0),
            ],
            width: 4,
            height: 1,
            cursor: None,
            hyperlinks: Vec::new(),
            graphics: Vec::new(),
        };
        let runs = row_runs(&frame, 0, &Palette::default());
        let texts = runs
            .iter()
            .map(|run| (run.text.as_str(), run.column))
            .collect::<Vec<_>>();
        assert_eq!(texts, [("ab", 0), ("c", 2), ("d", 3)]);
        assert!(runs[1].bold);
        assert_eq!(runs[1].foreground, 0xff0000);
    }

    #[test]
    fn a_wide_character_stands_alone_at_its_column_over_two_cells() {
        let mut tail = cell("", 0, 0, 0);
        tail.skip = true;
        let frame = FrameData {
            cells: vec![
                cell("a", 0, 0, 0),
                cell("日", 0, 0, 0),
                tail,
                cell("本", 0, 0, 0),
                // A spacer without the skip mark still adds no blank.
                cell("", 0, 0, 0),
                cell("x", 0, 0, 0),
                cell("y", 0, 0, 0),
            ],
            width: 7,
            height: 1,
            cursor: None,
            hyperlinks: Vec::new(),
            graphics: Vec::new(),
        };
        let runs = row_runs(&frame, 0, &Palette::default());
        let placed = runs
            .iter()
            .map(|run| (run.column, run.width, run.text.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            placed,
            vec![(0, 1, "a"), (1, 2, "日"), (3, 2, "本"), (5, 2, "xy")],
            "each wide character is drawn at its own cell, so a font's wider glyphs cannot push the rest along"
        );
    }

    #[test]
    fn a_blank_after_a_wide_character_is_its_other_half() {
        // What a 0.9.517 server sends for the second half of a wide character.
        let frame = FrameData {
            cells: vec![
                cell("認", 0, 0, 0),
                cell(" ", 0, 0, 0),
                cell("証", 0, 0x02_11_22_33, 0),
                cell(" ", 0, 0, 0),
                cell(" ", 0, 0, 0),
                cell("x", 0, 0, 0),
            ],
            width: 6,
            height: 1,
            cursor: None,
            hyperlinks: Vec::new(),
            graphics: Vec::new(),
        };
        let runs = row_runs(&frame, 0, &Palette::default());
        let placed = runs
            .iter()
            .map(|run| (run.column, run.width, run.text.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            placed,
            vec![(0, 2, "認"), (2, 2, "証"), (4, 2, " x")],
            "a wide character keeps both its cells, so it is drawn full size"
        );
        assert_eq!(
            runs[1].background,
            Some(0x112233),
            "its own background covers both"
        );
    }

    #[test]
    fn a_blank_after_an_emoji_with_its_presentation_selector_keeps_its_own_cell() {
        // The terminal gives `⚠️` one cell, so the blank after it is a cell
        // of its own, styled like it or not.
        let themed = 0x02_10_10_10;
        let frame = FrameData {
            cells: vec![
                cell("⚠️", 0, themed, 0),
                cell(" ", 0, 0x02_aa_00_00, 0),
                cell("⚠️", 0, themed, 0),
                cell(" ", 0, themed, 0),
                cell("漢", 0, themed, 0),
                // A server with a theme's background sends the half in it.
                cell(" ", 0, themed, 0),
            ],
            width: 6,
            height: 1,
            cursor: None,
            hyperlinks: Vec::new(),
            graphics: Vec::new(),
        };
        let runs = row_runs(&frame, 0, &Palette::default());
        let placed = runs
            .iter()
            .map(|run| (run.column, run.width, run.text.as_str(), run.background))
            .collect::<Vec<_>>();
        assert_eq!(
            placed,
            vec![
                (0, 1, "⚠️", Some(0x101010)),
                (1, 1, " ", Some(0xaa0000)),
                (2, 1, "⚠️", Some(0x101010)),
                (3, 1, " ", Some(0x101010)),
                (4, 2, "漢", Some(0x101010)),
            ]
        );
    }

    #[test]
    fn reversed_cells_swap_their_colors() {
        let palette = Palette::default();
        let frame = FrameData {
            cells: vec![cell("r", 0x02_11_11_11, 0x02_22_22_22, REVERSED)],
            width: 1,
            height: 1,
            cursor: None,
            hyperlinks: Vec::new(),
            graphics: Vec::new(),
        };
        let run = &row_runs(&frame, 0, &palette)[0];
        assert_eq!(run.foreground, 0x222222);
        assert_eq!(run.background, Some(0x111111));
    }

    #[test]
    fn cells_of_one_background_make_one_span_whatever_their_text() {
        let blue = 0x02_00_00_ff;
        let frame = FrameData {
            cells: vec![
                cell("─", 0, blue, 0),
                cell("─", 0, blue, 0),
                cell("a", 0, blue, BOLD),
                cell("─", 0, 0, 0),
                cell("─", 0, blue, 0),
            ],
            width: 5,
            height: 1,
            cursor: None,
            hyperlinks: Vec::new(),
            graphics: Vec::new(),
        };
        let runs = row_runs(&frame, 0, &Palette::default());
        assert_eq!(runs.len(), 5);
        assert_eq!(
            background_spans(&runs),
            [
                Span {
                    column: 0,
                    width: 3,
                    color: 0x0000ff
                },
                Span {
                    column: 4,
                    width: 1,
                    color: 0x0000ff
                },
            ]
        );
    }
}
