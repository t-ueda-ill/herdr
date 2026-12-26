//! The message that hands a failed check back to its agent.

use super::Run;

const LINES_SENT: usize = 60;
const BYTES_SENT: usize = 8 * 1024;

/// What a check wrote, as text a terminal can show or take. Why the last part
/// of a line only: a progress bar draws over itself with `\r`.
pub(crate) fn plain(output: &str) -> String {
    let text = crate::app::strip_terminal_control_sequences(output.as_bytes());
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let line = line.trim_end_matches('\r');
            let drawn = line.rsplit('\r').next().unwrap_or_default();
            drawn
                .replace('\t', "    ")
                .chars()
                .filter(|letter| !super::is_deceptive(*letter))
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    lines.join("\n").trim_matches('\n').to_owned()
}

/// The end of `text` that fits a message, and whether something is missing.
fn excerpt(text: &str) -> (&str, bool) {
    let mut from = text
        .rmatch_indices('\n')
        .nth(LINES_SENT - 1)
        .map_or(0, |(at, _)| at + 1);
    let least = text.len().saturating_sub(BYTES_SENT);
    if from < least {
        // Why at the next line: a cut line reads as something it is not. One
        // that is longer than the room is cut all the same.
        from = text[..]
            .match_indices('\n')
            .map(|(at, _)| at + 1)
            .find(|at| *at >= least && *at < text.len())
            .unwrap_or_else(|| {
                (least..text.len())
                    .find(|at| text.is_char_boundary(*at))
                    .unwrap_or(text.len())
            });
    }
    (&text[from..], from > 0)
}

/// Why in English: Herdr does not know which language the agent uses.
pub(crate) fn message(run: &Run, note: &str) -> Option<String> {
    let (check, result) = run.failure()?;
    let output = plain(&result.output);
    let (shown, cut) = excerpt(&output);
    let ended = match result.exit_code {
        Some(code) if !result.timed_out => format!("exited with {code}"),
        _ => format!("did not finish in {} minutes", check.timeout_minutes),
    };
    let mut text = format!(
        "The checks failed on your work.\n\n`{}` ran `{}` and {ended}.",
        check.name, check.run
    );
    if shown.is_empty() {
        text.push_str(" It wrote nothing.\n");
    } else {
        text.push_str(if cut || result.truncated {
            " The end of its output:\n\n"
        } else {
            " Its output:\n\n"
        });
        for line in shown.lines() {
            // Why indented: the agent can tell the output from the request.
            text.push_str(if line.is_empty() { "" } else { "    " });
            text.push_str(line);
            text.push('\n');
        }
    }
    let note = crate::assumptions::one_line(note);
    if !note.is_empty() {
        text.push_str(&format!("\nMy note: {note}\n"));
    }
    text.push_str(
        "\nFix the cause and keep the rest of the work. Do not weaken the checks or the tests to \
         make them pass. If a check itself is wrong, tell me instead of changing it.",
    );
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{Location, VerifyState};
    use crate::verify::{Asked, CheckResult, Definition, Ending, Place, VerifyTable};

    fn failed(output: &str, exit_code: Option<i32>) -> Run {
        let mut table = VerifyTable::default();
        let definition = Definition::parse(
            b"[[check]]\nname = \"lint\"\nrun = \"just lint\"\n[[check]]\nname = \"test\"\nrun = \"just test\"\n",
        )
        .unwrap();
        let place = Place {
            location: Location::new(None, None),
            top: "/work/api".into(),
            git_dir: "/work/api/.git".into(),
        };
        table.begin(Asked::default(), place, definition.clone(), 1);
        let id = table.iter().next().unwrap().id;
        table.allow(id, &definition.sha256).unwrap();
        for (output, exit_code) in [("fine", Some(0)), (output, exit_code)] {
            table.add_result(
                id,
                CheckResult {
                    exit_code,
                    timed_out: exit_code.is_none(),
                    output: output.into(),
                    truncated: false,
                },
            );
        }
        table.finish(
            id,
            Ending {
                state: VerifyState::Failed,
                tree: Some("aa".into()),
                reason: None,
                guards_changed: false,
                guards_unknown: false,
            },
            2,
        );
        table.get(id).unwrap().clone()
    }

    #[test]
    fn the_message_names_the_failed_check_and_carries_its_output_and_the_note() {
        let text = message(
            &failed("FAIL one\n\nleft: 2", Some(1)),
            "  empty rows\ncount ",
        )
        .unwrap();

        assert!(text.contains("`test` ran `just test` and exited with 1. Its output:"));
        assert!(text.contains("    FAIL one\n\n    left: 2\n"));
        assert!(text.contains("My note: empty rows count\n"));
        assert!(!text.contains("fine"), "the check that passed: {text}");
    }

    #[test]
    fn a_check_that_ran_out_of_time_or_wrote_nothing_is_told_as_such() {
        let text = message(&failed("", None), "").unwrap();

        assert!(text.contains("did not finish in 10 minutes. It wrote nothing."));
        assert!(!text.contains("My note"));
    }

    #[test]
    fn only_the_end_of_a_long_output_is_sent() {
        let long: String = (0..500).map(|line| format!("line {line}\n")).collect();

        let text = message(&failed(&long, Some(1)), "").unwrap();

        assert!(text.contains("The end of its output:"));
        assert!(text.contains("    line 440\n") && text.contains("    line 499\n"));
        assert!(!text.contains("line 439\n"));
    }

    #[test]
    fn long_lines_do_not_make_a_long_message() {
        for output in [
            "あ".repeat(20_000),
            format!("{}\nthe end", "x".repeat(20_000)),
            "y".repeat(1_000).add_lines(40),
        ] {
            let text = message(&failed(&output, Some(1)), "").unwrap();

            assert!(text.len() < BYTES_SENT + 1024, "{}", text.len());
            assert!(text.contains(&output[output.len() - 6..]));
        }
    }

    trait AddLines {
        fn add_lines(self, count: usize) -> String;
    }

    impl AddLines for String {
        fn add_lines(self, count: usize) -> String {
            vec![self; count].join("\n")
        }
    }

    #[test]
    fn colors_progress_bars_and_control_bytes_do_not_reach_the_agent() {
        let shown = plain(
            "\x1b[31mred\x1b[0m\r\n10%\r50%\r100%\n\x1b]0;title\x07a\x08\u{202e}b\tc\x1b[201~\n",
        );

        assert_eq!(shown, "red\n100%\nab    c");
    }
}
