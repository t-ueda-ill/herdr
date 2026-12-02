//! How a file opens, chosen by the first rule whose glob matches it. Rules
//! live in this desktop's `settings.json` under `open_with`; the built-in
//! defaults come after them.
//!
//! ```json
//! { "open_with": [
//!     { "match": "*.csv", "app": ["C:/…/EXCEL.EXE", "{file}"] },
//!     { "match": "*.{png,pdf}", "app": "system" },
//!     { "match": "*.tsv", "terminal": ["vd", "{file}"] },
//!     { "match": "Makefile", "open": "editor" }
//! ] }
//! ```
//!
//! A pattern without `/` matches the file name; one with `/` matches the
//! path under the space's root (`**/*.ts`). Each rule is read on its own, so
//! a mistyped rule is skipped and named while the others still apply.
use globset::{GlobBuilder, GlobMatcher};
use serde_json::Value;

use crate::model::{preview_kind, PreviewKind};

/// Where a file opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opener {
    /// The built-in editor.
    Editor,
    /// The built-in preview tab.
    Preview,
    /// The browser preview the server serves.
    Browser,
    /// A command run where the file is, over the focused pane. Arguments may
    /// hold `{file}` and `{line}`.
    Terminal(Vec<String>),
    /// An application on this desktop.
    App(App),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum App {
    /// The desktop's default application for the file.
    System,
    /// A program and its arguments, which may hold `{file}` and `{line}`.
    Command(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct Rule {
    matcher: GlobMatcher,
    /// Whether the pattern names a path rather than a file name.
    by_path: bool,
    pub opener: Opener,
}

impl Rule {
    fn matches(&self, path: &str, relative: Option<&str>) -> bool {
        let path = path.replace('\\', "/");
        if self.by_path {
            let relative = relative.map(|r| r.replace('\\', "/"));
            relative
                .as_deref()
                .is_some_and(|relative| self.matcher.is_match(relative))
                || self.matcher.is_match(&path)
        } else {
            let name = path.rsplit('/').next().unwrap_or(&path);
            self.matcher.is_match(name)
        }
    }
}

/// Reads the rules, skipping the ones that do not read; each skipped rule
/// comes back as a message naming it.
pub fn rules(values: &[Value]) -> (Vec<Rule>, Vec<String>) {
    let mut rules = Vec::new();
    let mut problems = Vec::new();
    for (index, value) in values.iter().enumerate() {
        match rule(value) {
            Ok(rule) => rules.push(rule),
            Err(problem) => problems.push(format!("open_with rule {}: {problem}", index + 1)),
        }
    }
    (rules, problems)
}

fn rule(value: &Value) -> Result<Rule, String> {
    let object = value.as_object().ok_or("is not an object")?;
    let pattern = object
        .get("match")
        .and_then(Value::as_str)
        .filter(|pattern| !pattern.is_empty())
        .ok_or("has no \"match\" pattern")?;
    let glob = GlobBuilder::new(pattern)
        .case_insensitive(cfg!(any(windows, target_os = "macos")))
        .literal_separator(true)
        .build()
        .map_err(|error| format!("bad pattern {pattern:?}: {error}"))?;
    let argv = |key: &str| -> Result<Vec<String>, String> {
        let list = object
            .get(key)
            .and_then(Value::as_array)
            .ok_or(format!("\"{key}\" must be a list of arguments"))?;
        let argv: Option<Vec<String>> =
            list.iter().map(|v| v.as_str().map(str::to_owned)).collect();
        argv.filter(|argv| !argv.is_empty())
            .ok_or(format!("\"{key}\" must be a non-empty list of strings"))
    };
    let opener = match (
        object.get("open"),
        object.get("app"),
        object.get("terminal"),
    ) {
        (Some(open), None, None) => match open.as_str() {
            Some("editor") => Opener::Editor,
            Some("preview") => Opener::Preview,
            Some("browser") => Opener::Browser,
            _ => return Err("\"open\" must be \"editor\", \"preview\" or \"browser\"".into()),
        },
        (None, Some(Value::String(app)), None) if app == "system" => Opener::App(App::System),
        (None, Some(_), None) => Opener::App(App::Command(argv("app")?)),
        (None, None, Some(_)) => Opener::Terminal(argv("terminal")?),
        (None, None, None) => return Err("says neither \"open\", \"app\" nor \"terminal\"".into()),
        _ => return Err("gives more than one of \"open\", \"app\" and \"terminal\"".into()),
    };
    Ok(Rule {
        matcher: glob.compile_matcher(),
        by_path: pattern.contains('/'),
        opener,
    })
}

/// The built-in choice: the preview for images and the kinds the preview
/// reads (tables, trees, logs, recordings, notebooks, diffs), the editor
/// for everything else, Markdown and HTML included.
pub fn default_opener(path: &str) -> Opener {
    match preview_kind(path) {
        None | Some(PreviewKind::Markdown | PreviewKind::Html) => Opener::Editor,
        Some(_) => Opener::Preview,
    }
}

/// The opener for `path`: the first matching rule, else the default.
/// `relative` is the path under the space's root, when it is under it.
pub fn choose(rules: &[Rule], path: &str, relative: Option<&str>) -> Opener {
    rules
        .iter()
        .find(|rule| rule.matches(path, relative))
        .map_or_else(|| default_opener(path), |rule| rule.opener.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> (Vec<Rule>, Vec<String>) {
        let values: Vec<Value> = serde_json::from_str(json).expect("json");
        rules(&values)
    }

    #[test]
    fn reads_each_rule_on_its_own_and_names_the_bad_ones() {
        let (rules, problems) = read(
            r#"[
                {"match": "*.csv", "app": ["excel", "{file}"]},
                {"match": "*.{png,pdf}", "app": "system"},
                {"match": "*.tsv", "terminal": ["vd", "{file}"]},
                {"match": "*.html", "open": "browser"},
                {"match": "Makefile", "open": "editor"},
                {"match": "*.x", "open": "nowhere"},
                {"match": "[", "open": "editor"},
                {"open": "editor"},
                {"match": "*.y", "app": []},
                {"match": "*.z", "open": "editor", "app": "system"},
                "text"
            ]"#,
        );
        assert_eq!(rules.len(), 5);
        assert_eq!(
            rules[0].opener,
            Opener::App(App::Command(vec!["excel".into(), "{file}".into()]))
        );
        assert_eq!(rules[1].opener, Opener::App(App::System));
        assert_eq!(
            rules[2].opener,
            Opener::Terminal(vec!["vd".into(), "{file}".into()])
        );
        assert_eq!(rules[3].opener, Opener::Browser);
        assert_eq!(problems.len(), 6);
        assert!(problems[0].starts_with("open_with rule 6:"), "{problems:?}");
        assert!(
            problems[5].starts_with("open_with rule 11:"),
            "{problems:?}"
        );
    }

    #[test]
    fn the_first_matching_rule_wins_and_defaults_come_last() {
        let (rules, _) = read(
            r#"[
                {"match": "src/**/*.rs", "open": "browser"},
                {"match": "*.rs", "open": "preview"},
                {"match": "*.cast.gz", "open": "editor"},
                {"match": "Makefile", "open": "preview"}
            ]"#,
        );
        assert_eq!(
            choose(&rules, "/r/src/a/b.rs", Some("src/a/b.rs")),
            Opener::Browser
        );
        assert_eq!(
            choose(&rules, "/r/tests/b.rs", Some("tests/b.rs")),
            Opener::Preview
        );
        assert_eq!(
            choose(&rules, "/r/x.cast.gz", Some("x.cast.gz")),
            Opener::Editor
        );
        assert_eq!(
            choose(&rules, "/r/Makefile", Some("Makefile")),
            Opener::Preview
        );
        assert_eq!(
            choose(&rules, "/r/main.go", Some("main.go")),
            Opener::Editor
        );
        assert_eq!(choose(&rules, "/r/logo.png", None), Opener::Preview);
        assert_eq!(choose(&rules, "/r/fix.patch", None), Opener::Preview);
        assert_eq!(choose(&rules, "/r/data.csv", None), Opener::Preview);
        assert_eq!(choose(&rules, "/r/README.md", None), Opener::Editor);
        assert_eq!(choose(&rules, "/r/index.html", None), Opener::Editor);
        assert_eq!(
            choose(&rules, r"C:\r\src\a.rs", Some(r"src\a.rs")),
            Opener::Browser
        );
    }
}
