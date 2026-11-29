//! The text a content search replacement writes through `files.replace`,
//! shared by every client so a match is replaced the same way everywhere.

use regex::RegexBuilder;

/// The search a replacement follows, with the text that replaces each match.
#[derive(Clone, Copy, Debug)]
pub struct ReplaceQuery<'a> {
    pub query: &'a str,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    /// With `regex`, `$1` and `${name}` name capture groups.
    pub replacement: &'a str,
}

/// `text` with the matches at `offsets` (UTF-8 byte ranges a search
/// reported) replaced. Fails when the query no longer finds exactly those
/// matches, so a file edited since the search is never patched blindly.
pub fn replaced_text(
    query: &ReplaceQuery<'_>,
    text: &str,
    offsets: &[(usize, usize)],
) -> Result<String, String> {
    let mut source = if query.regex {
        query.query.to_owned()
    } else {
        regex::escape(query.query)
    };
    if query.whole_word {
        source = format!(r"\b(?:{source})\b");
    }
    let regex = RegexBuilder::new(&source)
        .case_insensitive(!query.case_sensitive)
        .build()
        .map_err(|error| error.to_string())?;
    let wanted: std::collections::BTreeSet<_> = offsets.iter().copied().collect();
    let mut edits = Vec::new();
    for captures in regex.captures_iter(text) {
        let Some(found) = captures.get(0) else {
            continue;
        };
        if !wanted.contains(&(found.start(), found.end())) {
            continue;
        }
        let replacement = if query.regex {
            let mut value = String::new();
            captures.expand(query.replacement, &mut value);
            value
        } else {
            query.replacement.to_owned()
        };
        edits.push((found.start(), found.end(), replacement));
    }
    if edits.len() != wanted.len() {
        return Err("search matches changed; search again".into());
    }
    let mut after = text.to_owned();
    for (start, end, replacement) in edits.into_iter().rev() {
        after.replace_range(start..end, &replacement);
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain<'a>(query: &'a str, replacement: &'a str) -> ReplaceQuery<'a> {
        ReplaceQuery {
            query,
            regex: false,
            case_sensitive: false,
            whole_word: false,
            replacement,
        }
    }

    #[test]
    fn only_the_chosen_matches_are_replaced() {
        let text = "foo bar foo baz foo";
        let after = replaced_text(&plain("foo", "qux"), text, &[(0, 3), (16, 19)]).unwrap();
        assert_eq!(after, "qux bar foo baz qux");
    }

    #[test]
    fn a_plain_query_is_literal_and_ignores_case_by_default() {
        let after = replaced_text(&plain("a.b", "X"), "A.B axb", &[(0, 3)]).unwrap();
        assert_eq!(after, "X axb");
    }

    #[test]
    fn a_regex_replacement_expands_capture_groups() {
        let query = ReplaceQuery {
            query: r"(\w+)@(\w+)",
            regex: true,
            case_sensitive: true,
            whole_word: false,
            replacement: "$2 at $1",
        };
        let after = replaced_text(&query, "me@host", &[(0, 7)]).unwrap();
        assert_eq!(after, "host at me");
    }

    #[test]
    fn whole_word_skips_matches_inside_words() {
        let query = ReplaceQuery {
            whole_word: true,
            ..plain("cat", "dog")
        };
        assert_eq!(
            replaced_text(&query, "cat concat", &[(0, 3)]).unwrap(),
            "dog concat"
        );
        assert!(replaced_text(&query, "cat concat", &[(0, 3), (7, 10)]).is_err());
    }

    #[test]
    fn a_match_the_query_no_longer_finds_is_an_error() {
        assert!(replaced_text(&plain("foo", "x"), "bar foo", &[(0, 3)]).is_err());
    }
}
