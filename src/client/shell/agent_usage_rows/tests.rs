use super::*;

/// 2026-12-08 (Tuesday) 12:00:00 UTC.
const NOW: i64 = 1_796_731_200;

fn utc(seconds: i64) -> Option<time::PrimitiveDateTime> {
    let at = time::OffsetDateTime::from_unix_timestamp(seconds).ok()?;
    Some(time::PrimitiveDateTime::new(at.date(), at.time()))
}

fn window(minutes: u32, used_percent: u8, resets_at: i64) -> ClientShellUsageWindow {
    ClientShellUsageWindow {
        minutes,
        used_percent,
        resets_at,
    }
}

fn account(
    agent: &str,
    label: &str,
    windows: Vec<ClientShellUsageWindow>,
) -> ClientShellAgentUsage {
    ClientShellAgentUsage {
        agent: agent.into(),
        account_label: label.into(),
        windows,
    }
}

fn text(line: &[Span]) -> String {
    line.iter().map(|span| span.text.as_str()).collect()
}

#[test]
fn each_kind_gets_a_heading_and_each_account_a_row_with_5h_then_1w() {
    let usage = vec![
        account(
            "claude",
            "me",
            vec![
                window(10_080, 18, NOW + 3 * 86_400),
                window(300, 42, NOW + 9_000),
            ],
        ),
        account("claude", "work", vec![window(300, 30, NOW + 3_600)]),
        account("codex", "9f3a21", vec![window(300, 5, NOW + 60)]),
    ];

    let lines: Vec<String> = usage_lines(&usage, UsageStyle::Clock, 26, NOW, utc)
        .iter()
        .map(|line| text(line))
        .collect();

    assert_eq!(
        lines,
        vec![
            " claude",
            "  me     42% 14:30 18% Fri",
            "  work   30% 13:00",
            " codex",
            "  9f3a21  5% 12:01",
        ]
    );
}

#[test]
fn a_full_row_fits_the_default_26_cell_sidebar() {
    let usage = vec![account(
        "claude",
        "abcdef",
        vec![
            window(300, 100, NOW + 60),
            window(10_080, 100, NOW + 86_400 * 2),
        ],
    )];

    let lines = usage_lines(&usage, UsageStyle::Clock, 26, NOW, utc);
    assert_eq!(text(&lines[1]), "  abcd 100% 12:01 100% Thu");

    let usual = vec![account(
        "claude",
        "abcdef",
        vec![
            window(300, 42, NOW + 60),
            window(10_080, 18, NOW + 86_400 * 2),
        ],
    )];
    assert_eq!(
        text(&usage_lines(&usual, UsageStyle::Clock, 26, NOW, utc)[1]),
        "  abcdef 42% 12:01 18% Thu"
    );
    assert_eq!(
        text(&usage_lines(&usual, UsageStyle::Clock, 24, NOW, utc)[1]),
        "  abcd 42% 12:01 18% Thu"
    );
}

#[test]
fn a_window_past_its_reset_shows_a_dash_and_keeps_the_columns() {
    let usage = vec![account(
        "claude",
        "me",
        vec![
            window(300, 42, NOW - 1),
            window(10_080, 18, NOW + 86_400 * 2),
        ],
    )];

    let line = &usage_lines(&usage, UsageStyle::Clock, 26, NOW, utc)[1];
    assert_eq!(text(line), "  me       –       18% Thu");
    assert_eq!(line[1].tone, Tone::Dim);
}

#[test]
fn high_usage_is_marked_yellow_then_red() {
    let usage = vec![account(
        "codex",
        "me",
        vec![window(300, 83, NOW + 60), window(10_080, 96, NOW + 86_400)],
    )];

    let line = &usage_lines(&usage, UsageStyle::Clock, 26, NOW, utc)[1];
    let tones: Vec<Tone> = line.iter().map(|span| span.tone).collect();
    assert_eq!(
        tones,
        vec![Tone::Label, Tone::Warn, Tone::Dim, Tone::Danger, Tone::Dim]
    );
}

#[test]
fn each_kind_heading_and_each_account_take_one_row() {
    let usage = vec![
        account(
            "claude",
            "me",
            vec![window(300, 1, NOW - 5), window(10_080, 1, NOW + 50)],
        ),
        account("codex", "me", vec![window(300, 1, NOW + 20)]),
    ];

    assert_eq!(line_count(&usage), 4);
}

#[test]
fn a_wide_label_is_cut_by_cells_so_the_row_still_fits() {
    let usage = vec![account(
        "claude",
        "仕事用アカウント",
        vec![
            window(300, 42, NOW + 60),
            window(10_080, 18, NOW + 86_400 * 2),
        ],
    )];

    let line = text(&usage_lines(&usage, UsageStyle::Clock, 26, NOW, utc)[1]);
    assert_eq!(line, "  仕事用 42% 12:01 18% Thu");
    assert_eq!(crate::client::shell::render::display_width(&line), 26);
}

/// A default sidebar is 26 cells, one of them its divider.
const SIDEBAR_CONTENT_CELLS: usize = 25;

#[test]
fn each_style_fits_the_default_sidebar() {
    let usage = vec![account(
        "claude",
        "me",
        vec![
            window(300, 42, NOW + 2 * 3_600 + 13 * 60),
            window(10_080, 18, NOW + 3 * 86_400 + 4 * 3_600),
        ],
    )];
    let row = |style| text(&usage_lines(&usage, style, SIDEBAR_CONTENT_CELLS, NOW, utc)[1]);

    assert_eq!(row(UsageStyle::Clock), "  me    42% 14:13 18% Fri");
    assert_eq!(row(UsageStyle::Countdown), "  me   42% 2h13m 18% 3d4h");
    assert_eq!(row(UsageStyle::Bar), "  me  █▋░░ 14:13 ▊░░░ Fri");
    assert_eq!(row(UsageStyle::Pace), "  me  42%▼ 14:13 18%▼ Fri");
}

#[test]
fn full_windows_never_clip_their_values_in_any_style() {
    let usage = vec![account(
        "claude",
        "abcdef",
        vec![
            window(300, 100, NOW + 9 * 3_600 + 59 * 60),
            window(10_080, 100, NOW + 6 * 86_400 + 23 * 3_600),
        ],
    )];

    for style in UsageStyle::ALL {
        let row = text(&usage_lines(&usage, style, SIDEBAR_CONTENT_CELLS, NOW, utc)[1]);
        assert!(
            display_width(&row) as usize <= SIDEBAR_CONTENT_CELLS,
            "{style:?}: {row:?}"
        );
        assert!(row.starts_with("  a"), "{style:?}: {row:?}");
    }
}

/// The narrowest sidebar (18 columns) leaves 17 cells beside the divider.
const NARROWEST_CONTENT_CELLS: usize = 17;

#[test]
fn a_sidebar_too_narrow_for_the_resets_keeps_every_percent_whole() {
    let usage = vec![account(
        "claude",
        "abcdef",
        vec![
            window(300, 100, NOW + 4 * 3_600 + 59 * 60),
            window(10_080, 100, NOW + 6 * 86_400 + 23 * 3_600),
        ],
    )];

    for style in UsageStyle::ALL {
        let row = text(&usage_lines(&usage, style, NARROWEST_CONTENT_CELLS, NOW, utc)[1]);
        assert!(
            display_width(&row) as usize <= NARROWEST_CONTENT_CELLS,
            "{style:?}: {row:?}"
        );
        if style != UsageStyle::Bar {
            assert_eq!(row.matches("100%").count(), 2, "{style:?}: {row:?}");
        }
        assert!(row.starts_with("  a"), "{style:?}: {row:?}");
    }
}

#[test]
fn the_resets_stay_while_the_row_fits() {
    let usage = vec![account(
        "claude",
        "me",
        vec![
            window(300, 42, NOW + 3_600),
            window(10_080, 18, NOW + 86_400),
        ],
    )];

    let row = text(&usage_lines(&usage, UsageStyle::Clock, SIDEBAR_CONTENT_CELLS, NOW, utc)[1]);

    assert_eq!(row, "  me    42% 13:00 18% Wed");
}

#[test]
fn a_wide_first_character_of_the_account_always_shows() {
    let usage = vec![account(
        "claude",
        "仕事用",
        vec![
            window(300, 100, NOW + 4 * 3_600 + 59 * 60),
            window(10_080, 100, NOW + 6 * 86_400 + 23 * 3_600),
        ],
    )];

    for width in [NARROWEST_CONTENT_CELLS, SIDEBAR_CONTENT_CELLS] {
        for style in UsageStyle::ALL {
            let row = text(&usage_lines(&usage, style, width, NOW, utc)[1]);
            assert!(display_width(&row) as usize <= width, "{style:?}: {row:?}");
            assert!(row.starts_with("  仕"), "{width} {style:?}: {row:?}");
        }
    }
}
