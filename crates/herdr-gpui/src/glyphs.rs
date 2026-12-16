//! Box-drawing characters and block elements drawn as shapes that fill
//! their cell, rather than from the font. Why: a font's `─` need not span
//! the cell's width, and none spans the line height the window adds, so a
//! box drawn by a program shows gaps where its lines meet.
//!
//! Every shape is in the cell's own device pixels, from its top left
//! corner. Given a cell and a thickness of whole pixels, a line starts and
//! ends on whole pixels, so it has the same thickness in every cell.

/// The cell a shape fills, and how thick its lines are.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub width: f32,
    pub height: f32,
    /// A light line's thickness; a heavy one is twice it.
    pub light: f32,
}

impl Metrics {
    /// The thickness a font of `font_size` pixels gives a light line. Given
    /// whole pixels, every piece starts and ends on whole pixels.
    pub fn for_font(width: f32, height: f32, font_size: f32) -> Self {
        Self {
            width,
            height,
            light: (font_size / 14.).round().max(1.),
        }
    }

    fn heavy(&self) -> f32 {
        self.light * 2.
    }

    /// How far each line of a double line lies from the cell's centre.
    fn gap(&self) -> f32 {
        (self.light * 1.5).round().max(2.)
    }
}

/// Which corner of a rounded corner's box is round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

/// One part of a shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Piece {
    /// A box filled with the text colour at `alpha`.
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        alpha: f32,
    },
    /// The two edges of a box that meet at `corner`, `thickness` thick,
    /// joined by a quarter circle there.
    Arc {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        thickness: f32,
        corner: Corner,
    },
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Piece {
    Piece::Rect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
        alpha: 1.,
    }
}

/// The weight of each arm: 0 none, 1 light, 2 heavy, 3 double.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Arms {
    left: u8,
    right: u8,
    up: u8,
    down: u8,
}

/// The arms of U+2500..U+257F, as left, right, up and down weights, or a
/// mark for the ones drawn another way: `-3`/`-4`/`-2` dashes, `r` a
/// rounded corner, `x` a diagonal left to the font.
const BOX: [&str; 128] = [
    // 2500
    "1100", "2200", "0011", "0022", "-3h1", "-3h2", "-3v1", "-3v2", "-4h1", "-4h2", "-4v1", "-4v2",
    "0101", "0201", "0102", "0202", // 2510
    "1001", "2001", "1002", "2002", "0110", "0210", "0120", "0220", "1010", "2010", "1020", "2020",
    "0111", "0211", "0121", "0112", // 2520
    "0122", "0221", "0212", "0222", "1011", "2011", "1021", "1012", "1022", "2021", "2012", "2022",
    "1101", "2101", "1201", "2201", // 2530
    "1102", "2102", "1202", "2202", "1110", "2110", "1210", "2210", "1120", "2120", "1220", "2220",
    "1111", "2111", "1211", "2211", // 2540
    "1121", "1112", "1122", "2121", "1221", "2112", "1212", "2221", "2212", "2122", "1222", "2222",
    "-2h1", "-2h2", "-2v1", "-2v2", // 2550
    "3300", "0033", "0301", "0103", "0303", "3001", "1003", "3003", "0310", "0130", "0330", "3010",
    "1030", "3030", "0311", "0133", // 2560
    "0333", "3011", "1033", "3033", "3301", "1103", "3303", "3310", "1130", "3330", "3311", "1133",
    "3333", "r", "r", "r", // 2570
    "r", "x", "x", "x", "1000", "0010", "0100", "0001", "2000", "0020", "0200", "0002", "1200",
    "0012", "2100", "0021",
];

/// The pieces that draw `ch` in a cell of `m`, or `None` when the font
/// draws it.
pub fn pieces(ch: char, m: Metrics) -> Option<Vec<Piece>> {
    let code = u32::from(ch);
    match code {
        0x2500..=0x257f => {
            let mark = BOX[(code - 0x2500) as usize];
            match mark.as_bytes() {
                [b'r'] => Some(vec![rounded(ch, m)]),
                [b'x'] => None,
                [b'-', count, axis, weight] => Some(dashes(
                    u32::from(count - b'0'),
                    *axis == b'h',
                    weight - b'0',
                    m,
                )),
                [left, right, up, down] => Some(lines(
                    Arms {
                        left: left - b'0',
                        right: right - b'0',
                        up: up - b'0',
                        down: down - b'0',
                    },
                    m,
                )),
                _ => None,
            }
        }
        0x2580..=0x259f => Some(block(code, m)),
        _ => None,
    }
}

fn thickness(weight: u8, m: Metrics) -> f32 {
    match weight {
        1 | 3 => m.light,
        2 => m.heavy(),
        _ => 0.,
    }
}

/// Where a line `t` thick around `center` starts and ends. Why the start
/// floored: a whole thickness then fills whole pixels, and a light and a
/// heavy line around one centre overlap.
fn span(center: f32, t: f32) -> (f32, f32) {
    let start = (center - t / 2.).floor();
    (start, start + t)
}

/// The line across an arm that the arm runs up to: its offset from the
/// centre toward the arm's far side, and its thickness.
type Across = (f32, f32);

/// What a single line runs up to: `opposite` is the arm in line with it,
/// `near` and `far` the two across.
fn across_single(opposite: u8, near: u8, far: u8, m: Metrics) -> Across {
    if near == 3 || far == 3 {
        if opposite != 0 || near != far {
            // Why to the far line when crossing: a single line crossing a
            // double one runs across it unbroken, and one meeting a double
            // line from one side reaches its far line.
            (m.gap(), m.light)
        } else {
            (-m.gap(), m.light)
        }
    } else {
        (0., thickness(near, m).max(thickness(far, m)))
    }
}

/// What one line of a double arm runs up to: `beside` is the arm across on
/// that line's side, `other` the one across on the other.
fn across_double(opposite: u8, beside: u8, other: u8, m: Metrics) -> Across {
    if beside == 3 || other == 3 {
        // Why stop short beside a double arm: the two meet as nested
        // corners, the inner line stopping at the inner line across.
        if beside != 0 {
            (-m.gap(), m.light)
        } else {
            (m.gap(), m.light)
        }
    } else if beside != 0 || other != 0 {
        (0., thickness(beside, m).max(thickness(other, m)))
    } else if opposite != 0 {
        (0., m.light)
    } else {
        (0., 0.)
    }
}

/// Lines from the centre to each edge that has an arm.
fn lines(arms: Arms, m: Metrics) -> Vec<Piece> {
    let (cx, cy) = (m.width / 2., m.height / 2.);
    let gap = m.gap();
    let mut out = Vec::new();
    // An arm from the left runs to the far edge of the line across it; one
    // from the right starts at that line's near edge.
    for (weight, opposite, left) in [
        (arms.left, arms.right, true),
        (arms.right, arms.left, false),
    ] {
        let along = |(offset, t): Across| {
            if left {
                (0., span(cx + offset, t).1)
            } else {
                (span(cx - offset, t).0, m.width)
            }
        };
        match weight {
            0 => {}
            3 => {
                for (offset, beside, other) in
                    [(-gap, arms.up, arms.down), (gap, arms.down, arms.up)]
                {
                    let (x0, x1) = along(across_double(opposite, beside, other, m));
                    let (y0, y1) = span(cy + offset, m.light);
                    out.push(rect(x0, y0, x1, y1));
                }
            }
            _ => {
                let (x0, x1) = along(across_single(opposite, arms.up, arms.down, m));
                let (y0, y1) = span(cy, thickness(weight, m));
                out.push(rect(x0, y0, x1, y1));
            }
        }
    }
    for (weight, opposite, up) in [(arms.up, arms.down, true), (arms.down, arms.up, false)] {
        let along = |(offset, t): Across| {
            if up {
                (0., span(cy + offset, t).1)
            } else {
                (span(cy - offset, t).0, m.height)
            }
        };
        match weight {
            0 => {}
            3 => {
                for (offset, beside, other) in
                    [(-gap, arms.left, arms.right), (gap, arms.right, arms.left)]
                {
                    let (y0, y1) = along(across_double(opposite, beside, other, m));
                    let (x0, x1) = span(cx + offset, m.light);
                    out.push(rect(x0, y0, x1, y1));
                }
            }
            _ => {
                let (y0, y1) = along(across_single(opposite, arms.left, arms.right, m));
                let (x0, x1) = span(cx, thickness(weight, m));
                out.push(rect(x0, y0, x1, y1));
            }
        }
    }
    out
}

/// `count` dashes along the cell, each a share of it with a gap after.
fn dashes(count: u32, horizontal: bool, weight: u8, m: Metrics) -> Vec<Piece> {
    let t = thickness(weight, m);
    let length = if horizontal { m.width } else { m.height };
    let share = length / count as f32;
    // Why the gap split around each dash: dashes of the next cell then
    // keep the same rhythm across the boundary.
    let gap = (share * 0.3).max(1.);
    (0..count)
        .map(|index| {
            let start = share * index as f32 + gap / 2.;
            let end = start + share - gap;
            if horizontal {
                let (y0, y1) = span(m.height / 2., t);
                rect(start, y0, end, y1)
            } else {
                let (x0, x1) = span(m.width / 2., t);
                rect(x0, start, x1, end)
            }
        })
        .collect()
}

/// `╭ ╮ ╯ ╰`: the two arms joined by a quarter circle.
fn rounded(ch: char, m: Metrics) -> Piece {
    let t = m.light;
    // Why the box starts where the lines start: its border then lies on the
    // lines that run on from the next cells.
    let (x0, x1) = span(m.width / 2., t);
    let (y0, y1) = span(m.height / 2., t);
    let (x0, x1, y0, y1, corner) = match ch {
        '╭' => (x0, m.width, y0, m.height, Corner::TopLeft),
        '╮' => (0., x1, y0, m.height, Corner::TopRight),
        '╯' => (0., x1, 0., y1, Corner::BottomRight),
        _ => (x0, m.width, 0., y1, Corner::BottomLeft),
    };
    Piece::Arc {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
        thickness: t,
        corner,
    }
}

/// U+2580..U+259F: eighths, halves, quadrants and shades.
fn block(code: u32, m: Metrics) -> Vec<Piece> {
    let (w, h) = (m.width, m.height);
    let part = |x0: f32, y0: f32, x1: f32, y1: f32| rect(x0 * w, y0 * h, x1 * w, y1 * h);
    let shade = |alpha: f32| Piece::Rect {
        x: 0.,
        y: 0.,
        w,
        h,
        alpha,
    };
    let quadrants = |marks: [bool; 4]| {
        // Upper left, upper right, lower left, lower right.
        let boxes = [
            (0., 0., 0.5, 0.5),
            (0.5, 0., 1., 0.5),
            (0., 0.5, 0.5, 1.),
            (0.5, 0.5, 1., 1.),
        ];
        boxes
            .into_iter()
            .zip(marks)
            .filter(|(_, on)| *on)
            .map(|((x0, y0, x1, y1), _)| part(x0, y0, x1, y1))
            .collect()
    };
    match code {
        0x2580 => vec![part(0., 0., 1., 0.5)],
        0x2581..=0x2588 => {
            let eighths = (code - 0x2580) as f32 / 8.;
            vec![part(0., 1. - eighths, 1., 1.)]
        }
        0x2589..=0x258f => {
            let eighths = (0x2590 - code) as f32 / 8.;
            vec![part(0., 0., eighths, 1.)]
        }
        0x2590 => vec![part(0.5, 0., 1., 1.)],
        0x2591 => vec![shade(0.25)],
        0x2592 => vec![shade(0.5)],
        0x2593 => vec![shade(0.75)],
        0x2594 => vec![part(0., 0., 1., 0.125)],
        0x2595 => vec![part(0.875, 0., 1., 1.)],
        0x2596 => quadrants([false, false, true, false]),
        0x2597 => quadrants([false, false, false, true]),
        0x2598 => quadrants([true, false, false, false]),
        0x2599 => quadrants([true, false, true, true]),
        0x259a => quadrants([true, false, false, true]),
        0x259b => quadrants([true, true, true, false]),
        0x259c => quadrants([true, true, false, true]),
        0x259d => quadrants([false, true, false, false]),
        0x259e => quadrants([false, true, true, false]),
        _ => quadrants([false, true, true, true]),
    }
}

/// `start..end` rounded to whole device pixels inside the cell
/// `low..high`, whose edges are whole already, and at least a pixel long;
/// as start and length. Why grown inward: grown outward, a thin piece at
/// an edge would spill into the next cell.
pub fn fit(start: f32, end: f32, low: f32, high: f32) -> (f32, f32) {
    let mut from = start.round().clamp(low, high);
    let mut to = end.round().clamp(low, high);
    if to - from < 1. {
        if from + 1. <= high {
            to = from + 1.;
        } else {
            from = (to - 1.).max(low);
        }
    }
    (from, to - from)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: Metrics = Metrics {
        width: 9.,
        height: 20.,
        light: 1.,
    };

    fn covers(pieces: &[Piece], x: f32, y: f32) -> bool {
        pieces.iter().any(|piece| match *piece {
            Piece::Rect {
                x: px, y: py, w, h, ..
            } => x >= px && x <= px + w && y >= py && y <= py + h,
            Piece::Arc { .. } => false,
        })
    }

    fn arms_of(ch: char) -> Option<Arms> {
        let mark = BOX[(u32::from(ch) - 0x2500) as usize].as_bytes();
        match mark {
            [l, r, u, d] if l.is_ascii_digit() => Some(Arms {
                left: l - b'0',
                right: r - b'0',
                up: u - b'0',
                down: d - b'0',
            }),
            _ => None,
        }
    }

    #[test]
    fn every_line_reaches_the_edges_its_arms_point_to_and_no_other() {
        let (cx, cy) = (CELL.width / 2., CELL.height / 2.);
        for code in 0x2500..=0x257f_u32 {
            let ch = char::from_u32(code).expect("char");
            let Some(arms) = arms_of(ch) else {
                continue;
            };
            let drawn = pieces(ch, CELL).expect("drawn");
            // A double arm's lines lie off the centre line.
            let off = |weight: u8| if weight == 3 { CELL.gap() } else { 0. };
            assert_eq!(
                covers(&drawn, 0., cy - off(arms.left)),
                arms.left != 0,
                "{ch} left"
            );
            assert_eq!(
                covers(&drawn, CELL.width, cy - off(arms.right)),
                arms.right != 0,
                "{ch} right"
            );
            assert_eq!(
                covers(&drawn, cx - off(arms.up), 0.),
                arms.up != 0,
                "{ch} up"
            );
            assert_eq!(
                covers(&drawn, cx - off(arms.down), CELL.height),
                arms.down != 0,
                "{ch} down"
            );
            for piece in &drawn {
                let Piece::Rect { x, y, w, h, .. } = *piece else {
                    continue;
                };
                assert!(
                    x >= 0. && y >= 0. && x + w <= CELL.width && y + h <= CELL.height,
                    "{ch} stays in its cell: {piece:?}"
                );
            }
        }
    }

    #[test]
    fn single_lines_meet_at_the_centre_and_double_ones_leave_it_open() {
        let (cx, cy) = (CELL.width / 2., CELL.height / 2.);
        for ch in ['─', '┼', '┌', '┏', '╋', '╪', '╫'] {
            assert!(covers(&pieces(ch, CELL).expect("drawn"), cx, cy), "{ch}");
        }
        for ch in ['╬', '╔', '╝', '║', '═'] {
            assert!(!covers(&pieces(ch, CELL).expect("drawn"), cx, cy), "{ch}");
        }
    }

    #[test]
    fn a_double_corner_nests_its_inner_line_inside_the_outer() {
        let drawn = pieces('╔', CELL).expect("drawn");
        let (cx, cy, gap) = (CELL.width / 2., CELL.height / 2., CELL.gap());
        // The outer corner closes; the inner one starts at the inner lines.
        assert!(covers(&drawn, cx - gap, cy - gap));
        assert!(covers(&drawn, cx + gap, cy + gap));
        // Between the two vertical lines, the inner horizontal one is absent,
        // and between the two horizontal ones the inner vertical one is.
        assert!(!covers(&drawn, cx, cy + gap));
        assert!(!covers(&drawn, cx + gap, cy));
    }

    #[test]
    fn rounded_corners_and_blocks_fill_their_share_of_the_cell() {
        assert!(matches!(
            pieces('╭', CELL).expect("drawn")[..],
            [Piece::Arc {
                corner: Corner::TopLeft,
                ..
            }]
        ));
        let upper = pieces('▀', CELL).expect("drawn");
        assert!(covers(&upper, 1., 1.) && !covers(&upper, 1., CELL.height - 1.));
        let full = pieces('█', CELL).expect("drawn");
        assert!(covers(&full, 0., 0.) && covers(&full, CELL.width, CELL.height));
        let quarter = pieces('▗', CELL).expect("drawn");
        assert!(covers(&quarter, CELL.width - 1., CELL.height - 1.) && !covers(&quarter, 1., 1.));
        assert!(matches!(
            pieces('▒', CELL).expect("drawn")[..],
            [Piece::Rect { alpha, .. }] if alpha == 0.5
        ));
    }

    #[test]
    fn dashes_keep_gaps_and_diagonals_and_other_text_stay_with_the_font() {
        let dashed = pieces('┄', CELL).expect("drawn");
        assert_eq!(dashed.len(), 3);
        assert!(!covers(&dashed, 0., CELL.height / 2.));
        assert_eq!(pieces('╱', CELL), None);
        assert_eq!(pieces('a', CELL), None);
        assert_eq!(pieces('日', CELL), None);
    }

    #[test]
    fn a_thin_piece_stays_inside_its_cell_and_keeps_a_pixel() {
        // At the right edge of a narrow cell it grows inward.
        assert_eq!(fit(4.725, 5.4, 0., 5.), (4., 1.));
        assert_eq!(fit(0.1, 0.2, 0., 5.), (0., 1.));
        assert_eq!(fit(2.4, 7.6, 0., 5.), (2., 3.));
    }

    #[test]
    fn lines_have_whole_edges_and_line_up_across_neighbouring_cells() {
        // Where a line lies across its length and how thick it is; a
        // dash's length is left for the renderer to round, and a short dash
        // can be as long as it is thick, so either axis may be the one.
        let whole = |pieces: &[Piece]| {
            pieces.iter().all(|piece| match *piece {
                Piece::Rect { x, y, w, h, .. } | Piece::Arc { x, y, w, h, .. } => {
                    let whole = |a: f32, b: f32| a.fract() == 0. && b.fract() == 0.;
                    whole(x, w) || whole(y, h)
                }
            })
        };
        // The band a horizontal line fills down the cell, or a vertical
        // one across it.
        let band = |ch: char, m: Metrics, horizontal: bool| {
            let pieces = pieces(ch, m).unwrap_or_default();
            pieces
                .iter()
                .filter_map(|piece| match *piece {
                    Piece::Rect { x: 0., y, h, .. } if horizontal => Some((y, h)),
                    Piece::Rect { x, y: 0., w, .. } if !horizontal => Some((x, w)),
                    _ => None,
                })
                .next()
        };
        for (width, height) in [(9., 20.), (10., 21.), (13., 26.)] {
            for light in [1., 2.] {
                let m = Metrics {
                    width,
                    height,
                    light,
                };
                for code in 0x2500..=0x259f_u32 {
                    let Some(ch) = char::from_u32(code) else {
                        continue;
                    };
                    if let Some(pieces) = pieces(ch, m) {
                        let block = code >= 0x2580;
                        assert!(block || whole(&pieces), "{ch} at {width}x{height}, {light}");
                    }
                }
                for (alone, crossing) in
                    [('─', '┼'), ('━', '╋'), ('─', '╫'), ('═', '╪'), ('═', '╬')]
                {
                    assert_eq!(
                        band(alone, m, true),
                        band(crossing, m, true),
                        "{alone} {crossing}"
                    );
                }
                for (alone, crossing) in
                    [('│', '┼'), ('┃', '╋'), ('│', '╪'), ('║', '╫'), ('║', '╬')]
                {
                    assert_eq!(
                        band(alone, m, false),
                        band(crossing, m, false),
                        "{alone} {crossing}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_light_line_grows_with_the_font_and_is_never_thinner_than_a_pixel() {
        assert_eq!(Metrics::for_font(8., 18., 12.).light, 1.);
        assert_eq!(Metrics::for_font(16., 36., 28.).light, 2.);
    }
}
