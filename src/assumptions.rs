//! What an agent decided without its user: the question herdr asks, the
//! answer it reads, and the message that carries the user's replies. Pure
//! text, no panes and no clock.

use crate::api::schema::{Assumption, AssumptionReply, AssumptionVerdict};

/// More than the question allows, so an agent that lists a few too many is
/// still read whole.
const MAX_ITEMS: usize = 20;
/// The placeholder of the question's own `Decided:` line. Why known here: the
/// screen an answer is read from can still show the question.
const DECIDED_PLACEHOLDER: &str = "one sentence";

/// Why English labels and not translated ones: the reader needs fixed words,
/// and herdr does not know which language the user writes in.
pub(crate) const QUESTION: &str = "\
Pause the work here. Do not change anything. From this conversation only, list for the user:
- what you decided or took for granted although the user's messages do not say it
- what is still undecided

Leave out what the user already approved and what you already asked them. Prefer beliefs about how the user works, what they want and what would trouble them over details of the implementation. Put the one that costs most if it is wrong first. List 5 at most, and fewer when there are fewer.

Write each as three lines, with a blank line between items. Keep the English labels, and write the rest in the language the user writes in.
Decided: one sentence
Basis: where the user's messages say it, or that they do not
If wrong: what would be wasted or what trouble it causes";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Label {
    Decided,
    Basis,
    IfWrong,
}

const LABELS: [(&str, Label); 3] = [
    ("decided", Label::Decided),
    ("basis", Label::Basis),
    ("if wrong", Label::IfWrong),
];

/// The label a line starts with and the text after it. Bullets, numbers and
/// Markdown emphasis before the label are skipped.
fn labelled(line: &str) -> Option<(Label, &str)> {
    let line = line.trim_start_matches(|c: char| !c.is_alphabetic());
    LABELS.iter().find_map(|(name, label)| {
        let head = line.get(..name.len())?;
        if !head.eq_ignore_ascii_case(name) {
            return None;
        }
        let rest = line[name.len()..].trim_start_matches(['*', '_', ' ']);
        let rest = rest.strip_prefix([':', '：'])?;
        Some((*label, rest.trim_start_matches(['*', '_']).trim()))
    })
}

/// Joins a wrapped line. Why no space between wide characters: Japanese and
/// Chinese do not put one there.
fn append(field: &mut String, line: &str) {
    let spaced = field.chars().next_back().is_some_and(|c| c.is_ascii())
        || line.chars().next().is_some_and(|c| c.is_ascii());
    if spaced && !field.is_empty() {
        field.push(' ');
    }
    field.push_str(line);
}

/// The part of `screen` below the first `mark`, which may be wrapped there;
/// none when `mark` is not on it. Why: a screen can still show the answer to
/// an earlier question, and only the prompt names this one's result file.
pub(crate) fn after<'a>(screen: &'a str, mark: &str) -> Option<&'a str> {
    let mark = mark
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<Vec<_>>();
    let cells = screen
        .char_indices()
        .filter(|(_, c)| !c.is_whitespace())
        .collect::<Vec<_>>();
    let found = cells
        .windows(mark.len().max(1))
        .find(|window| window.iter().map(|(_, c)| c).eq(mark.iter()))?;
    let (at, last) = found.last()?;
    screen.get(at + last.len_utf8()..)
}

/// The items in what the agent wrote, in its order; none when it kept to no
/// form herdr can read.
pub(crate) fn parse(text: &str) -> Vec<Assumption> {
    let mut items: Vec<Assumption> = Vec::new();
    let mut open: Option<Label> = None;
    for line in text.lines() {
        if let Some((label, rest)) = labelled(line) {
            if label == Label::Decided {
                items.push(Assumption {
                    decided: String::new(),
                    basis: String::new(),
                    if_wrong: String::new(),
                });
            }
            open = items.last_mut().map(|item| {
                *field(item, label) = rest.to_string();
                label
            });
        } else if line.trim().is_empty() {
            open = None;
        } else if let (Some(label), Some(item)) = (open, items.last_mut()) {
            append(field(item, label), line.trim());
        }
    }
    for item in &mut items {
        for text in [&mut item.decided, &mut item.basis, &mut item.if_wrong] {
            // Why here too: the user must see exactly what is sent back.
            *text = one_line(text);
        }
    }
    items.retain(|item| !item.decided.is_empty() && item.decided != DECIDED_PLACEHOLDER);
    items.truncate(MAX_ITEMS);
    items
}

fn field(item: &mut Assumption, label: Label) -> &mut String {
    match label {
        Label::Decided => &mut item.decided,
        Label::Basis => &mut item.basis,
        Label::IfWrong => &mut item.if_wrong,
    }
}

/// Why on one line: a line break in a reply could look like the next item.
///
/// Why without control characters: an escape sequence in the agent's file, or
/// in a reply, could end the paste early and press keys in the agent.
pub(crate) fn one_line(text: &str) -> String {
    let spaced = text.replace(char::is_whitespace, " ");
    spaced
        .replace(char::is_control, "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The message with the user's replies, or why they cannot be sent.
pub(crate) fn reply_text(
    items: &[Assumption],
    replies: &[AssumptionReply],
) -> Result<String, String> {
    if items.is_empty() {
        return Err("the agent listed nothing to answer".into());
    }
    if items.len() != replies.len() {
        return Err(format!(
            "{} items need {} replies, not {}",
            items.len(),
            items.len(),
            replies.len()
        ));
    }
    let mut message = String::from("I checked what you decided without me.\n");
    for (index, (item, reply)) in items.iter().zip(replies).enumerate() {
        let text = reply.text.as_deref().map(one_line).unwrap_or_default();
        let answer = match (reply.verdict, text.is_empty()) {
            (None, true) => return Err(format!("item {} has no reply", index + 1)),
            (None, false) => text,
            (Some(AssumptionVerdict::Right), true) => "right".into(),
            (Some(AssumptionVerdict::Right), false) => format!("right. {text}"),
            (Some(AssumptionVerdict::Wrong), true) => "wrong".into(),
            (Some(AssumptionVerdict::Wrong), false) => format!("wrong. {text}"),
        };
        message.push_str(&format!(
            "\n{}. {}\n   Answer: {answer}\n",
            index + 1,
            one_line(&item.decided)
        ));
    }
    message.push_str(
        "\nCorrect the work where an answer differs from what you decided, keep the rest, and go on. \
         Where I only wrote \"wrong\", ask me what is right before you change it.",
    );
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(decided: &str, basis: &str, if_wrong: &str) -> Assumption {
        Assumption {
            decided: decided.into(),
            basis: basis.into(),
            if_wrong: if_wrong.into(),
        }
    }

    fn verdict(verdict: AssumptionVerdict) -> AssumptionReply {
        AssumptionReply {
            verdict: Some(verdict),
            text: None,
        }
    }

    #[test]
    fn the_form_the_question_asks_for_is_read_in_order() {
        let text = "Decided: 1 回分を 1 ファイルに書く\nBasis: 使い方はメッセージにない\nIf wrong: 作り直しになる\n\nDecided: B\nBasis: b\nIf wrong: c\n";

        assert_eq!(
            parse(text),
            [
                item(
                    "1 回分を 1 ファイルに書く",
                    "使い方はメッセージにない",
                    "作り直しになる"
                ),
                item("B", "b", "c"),
            ]
        );
    }

    #[test]
    fn bullets_numbers_emphasis_and_wide_colons_do_not_hide_an_item() {
        for text in [
            "● Decided: A\n  Basis: b\n  If wrong: c",
            "1. **Decided:** A\n   **Basis:** b\n   **If wrong:** c",
            "- **Decided**: A\n- **Basis**: b\n- **If wrong**: c",
            "decided：A\nbasis：b\nif wrong：c",
        ] {
            assert_eq!(parse(text), [item("A", "b", "c")], "{text}");
        }
    }

    #[test]
    fn lines_the_screen_wrapped_are_joined_up_to_the_next_blank_line() {
        let text = "Decided: 数量の欄は\n  要らない\nBasis: not said in\n  the messages\nIf wrong: 書き足す\n\nI wrote the same to a file.";

        assert_eq!(
            parse(text),
            [item(
                "数量の欄は要らない",
                "not said in the messages",
                "書き足す"
            )]
        );
    }

    #[test]
    fn the_question_itself_on_the_screen_is_not_an_item() {
        assert_eq!(parse(QUESTION), []);
        let screen = format!("{QUESTION}\n\nDecided: A\nBasis: b\nIf wrong: c");
        assert_eq!(parse(&screen), [item("A", "b", "c")]);
    }

    #[test]
    fn only_what_follows_the_mark_counts_even_when_the_mark_is_wrapped() {
        let screen = "Decided: old\n> write to /tmp/ab\n  c/t_2.md.\nDecided: new";
        assert_eq!(after(screen, "/tmp/abc/t_2.md"), Some(".\nDecided: new"));
        assert_eq!(after(screen, "/tmp/abc/t_3.md"), None);
    }

    #[test]
    fn control_characters_reach_neither_the_screen_nor_the_agent() {
        let items = parse("Decided: A\u{1b}[201~\u{1b}[Z\u{9b}\u{7f}\tB\nBasis: b\u{7}");
        assert_eq!(items, [item("A[201~[Z B", "b", "")]);
        let raw = [item("A\u{1b}[201~", "", "")];
        let reply = AssumptionReply {
            verdict: None,
            text: Some("no\u{1b}[201~\rgo".into()),
        };
        let message = reply_text(&raw, &[reply]).unwrap();
        assert!(!message.contains(|c: char| c.is_control() && c != '\n'));
        assert!(message.contains("no[201~ go"), "{message}");
    }

    #[test]
    fn free_text_has_no_items() {
        assert_eq!(parse("該当なし。前提も未決事項もありません。"), []);
        assert_eq!(parse("Decided to go on. Basis for that is clear."), []);
    }

    #[test]
    fn an_item_may_lack_the_later_lines() {
        assert_eq!(
            parse("Decided: A\n\nDecided: B"),
            [item("A", "", ""), item("B", "", "")]
        );
    }

    #[test]
    fn the_replies_name_each_item_and_say_how_to_go_on() {
        let items = [item("A", "", ""), item("B", "", ""), item("C", "", "")];
        let replies = [
            verdict(AssumptionVerdict::Right),
            verdict(AssumptionVerdict::Wrong),
            AssumptionReply {
                verdict: None,
                text: Some("列は\n3 つ".into()),
            },
        ];

        let text = reply_text(&items, &replies).unwrap();

        assert!(text.contains("1. A\n   Answer: right\n"), "{text}");
        assert!(text.contains("2. B\n   Answer: wrong\n"), "{text}");
        assert!(text.contains("3. C\n   Answer: 列は 3 つ\n"), "{text}");
        assert!(text.contains("ask me what is right"), "{text}");
    }

    #[test]
    fn replies_that_leave_an_item_open_are_refused() {
        let items = [item("A", "", ""), item("B", "", "")];

        assert!(reply_text(&items, &[verdict(AssumptionVerdict::Right)]).is_err());
        assert!(reply_text(
            &items,
            &[
                verdict(AssumptionVerdict::Right),
                AssumptionReply::default()
            ]
        )
        .is_err());
        assert!(reply_text(&[], &[]).is_err());
    }
}
