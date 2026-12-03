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

/// Whether a read error is the server refusing the file as text (too
/// large, binary, not UTF-8), which another app may still open. Why by the
/// message: the refusal is an `invalid_params` like any bad request, and
/// only its advice tells it apart.
pub fn refused_as_text(error: &str) -> bool {
    error.ends_with("; open in external editor")
}

/// Whether the system's app for `path` runs it rather than shows it: the
/// types Windows executes on open. Why only these: any other type opens in
/// some viewer, and a notice offering "open" must not start a program.
pub fn runs_when_opened(path: &str) -> bool {
    const RUN: [&str; 12] = [
        "exe", "com", "bat", "cmd", "msi", "ps1", "vbs", "vbe", "js", "jse", "wsf", "scr",
    ];
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| RUN.iter().any(|run| run.eq_ignore_ascii_case(ext)))
}

/// The opener for `path`: the first matching rule, else the default.
/// `relative` is the path under the space's root, when it is under it.
pub fn choose(rules: &[Rule], path: &str, relative: Option<&str>) -> Opener {
    rules
        .iter()
        .find(|rule| rule.matches(path, relative))
        .map_or_else(|| default_opener(path), |rule| rule.opener.clone())
}

/// The ways offered for a one-off open of `path`: the built-in ones that
/// can show it, the system's app, then each application and command the
/// rules name, once.
pub fn choices(rules: &[Rule], path: &str, browser: bool) -> Vec<(String, Opener)> {
    let mut choices = vec![("Editor".to_owned(), Opener::Editor)];
    if preview_kind(path).is_some_and(PreviewKind::draws_in_tab) {
        choices.push(("Preview".to_owned(), Opener::Preview));
    }
    if browser {
        choices.push(("Browser preview".to_owned(), Opener::Browser));
    }
    choices.push(("The system's app".to_owned(), Opener::App(App::System)));
    for rule in rules {
        let label = match &rule.opener {
            Opener::Editor | Opener::Preview | Opener::Browser => continue,
            Opener::App(App::System) => "The system's app".to_owned(),
            Opener::App(App::Command(argv)) => program_name(argv),
            Opener::Terminal(argv) => format!("{} in the terminal", program_name(argv)),
        };
        if !choices.iter().any(|(_, opener)| *opener == rule.opener) {
            choices.push((label, rule.opener.clone()));
        }
    }
    choices
}

/// What a command runs, as a person would name it: `code` for
/// `["cmd", "/c", "code", …]`, `EXCEL` for `C:/…/EXCEL.EXE`.
fn program_name(argv: &[String]) -> String {
    let mut args = argv.iter().map(String::as_str);
    let mut program = args.next().unwrap_or_default();
    let base = |p: &str| -> String {
        let name = p.rsplit(['/', '\\']).next().unwrap_or(p);
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".exe") || lower.ends_with(".cmd") || lower.ends_with(".bat") {
            name[..name.len() - 4].to_owned()
        } else {
            name.to_owned()
        }
    };
    if base(program).eq_ignore_ascii_case("cmd") {
        let mut rest = args.skip_while(|arg| arg.starts_with('/'));
        if let Some(next) = rest.next() {
            program = next;
        }
    }
    base(program)
}

/// The pattern an "always open this kind" rule gets: `*.csv`, `*.cast.gz`
/// for a compressed file, or the whole name for one without an extension
/// (`Makefile`, `.bashrc`).
pub fn kind_pattern(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let parts: Vec<&str> = name.split('.').collect();
    let has_stem = parts.first().is_some_and(|stem| !stem.is_empty());
    match parts.len() {
        0 | 1 => name.to_owned(),
        2 if !has_stem => name.to_owned(),
        len => {
            let last = parts[len - 1];
            let compressed = matches!(
                last.to_ascii_lowercase().as_str(),
                "gz" | "bz2" | "xz" | "zst"
            );
            if compressed && len > 2 && (has_stem || len > 3) {
                format!("*.{}.{last}", parts[len - 2])
            } else {
                format!("*.{last}")
            }
        }
    }
}

/// A rule as it is written in `settings.json`.
pub fn rule_value(pattern: &str, opener: &Opener) -> Value {
    let mut rule = serde_json::Map::new();
    rule.insert("match".into(), Value::from(pattern));
    let (key, value) = match opener {
        Opener::Editor => ("open", Value::from("editor")),
        Opener::Preview => ("open", Value::from("preview")),
        Opener::Browser => ("open", Value::from("browser")),
        Opener::App(App::System) => ("app", Value::from("system")),
        Opener::App(App::Command(argv)) => ("app", Value::from(argv.clone())),
        Opener::Terminal(argv) => ("terminal", Value::from(argv.clone())),
    };
    rule.insert(key.into(), value);
    Value::Object(rule)
}

/// `argv` with `{file}` and `{line}` filled in; the line is 1 when unknown.
pub fn expand(argv: &[String], file: &str, line: Option<usize>) -> Vec<String> {
    let line = line.unwrap_or(1).to_string();
    // Why `{line}` first: a path holding `{line}` is passed as written.
    argv.iter()
        .map(|arg| arg.replace("{line}", &line).replace("{file}", file))
        .collect()
}

/// How a file reaches an application on this desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handoff {
    /// A path this desktop can open as it is.
    Path(String),
    /// A path in the default WSL distribution, which `wslpath -w` there
    /// turns into one this desktop can open. Why not built here: the
    /// default distribution's name is only known inside it.
    WslDefault(String),
    /// No path reaches it from here; the application gets a copy.
    Copy,
}

/// How `path`, a file of a server reached through `target`, reaches this
/// desktop's applications. `off_host` is whether the file is on an ssh host
/// or in a container the server reaches, rather than on the server's own.
pub fn handoff(target: &crate::connection::Target, off_host: bool, path: &str) -> Handoff {
    use crate::connection::Target;
    if off_host {
        return Handoff::Copy;
    }
    match target {
        Target::Local { .. } => Handoff::Path(path.to_owned()),
        Target::Wsl {
            distribution: Some(name),
        } => Handoff::Path(wsl_unc(name, path)),
        Target::Wsl { distribution: None } => Handoff::WslDefault(path.to_owned()),
        Target::Ssh { .. } => Handoff::Copy,
    }
}

/// A WSL path as Windows reaches it: `\\wsl.localhost\<name>\home\…`.
pub fn wsl_unc(distribution: &str, path: &str) -> String {
    format!(
        r"\\wsl.localhost\{distribution}\{}",
        path.trim_start_matches('/').replace('/', "\\")
    )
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

    #[test]
    fn offers_the_built_ins_then_each_named_program_once() {
        let (rules, _) = read(
            r#"[
                {"match": "*.csv", "app": ["C:/Office/EXCEL.EXE", "{file}"]},
                {"match": "*.tsv", "app": ["C:/Office/EXCEL.EXE", "{file}"]},
                {"match": "*.ts", "app": ["cmd", "/c", "code", "{file}"]},
                {"match": "*.log", "terminal": ["less", "{file}"]},
                {"match": "*.pdf", "app": "system"},
                {"match": "*.md", "open": "browser"}
            ]"#,
        );
        let labels: Vec<String> = choices(&rules, "/r/a.patch", false)
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        assert_eq!(
            labels,
            [
                "Editor",
                "Preview",
                "The system's app",
                "EXCEL",
                "code",
                "less in the terminal"
            ]
        );
        let html: Vec<String> = choices(&[], "/r/a.html", true)
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        assert_eq!(html, ["Editor", "Browser preview", "The system's app"]);
        let plain = choices(&[], "/r/a.rs", true);
        assert_eq!(plain[1], ("Browser preview".to_owned(), Opener::Browser));
        assert_eq!(plain.len(), 3);
    }

    #[test]
    fn an_always_rule_names_the_kind_and_reads_back() {
        assert_eq!(kind_pattern("/r/data.backup.csv"), "*.csv");
        assert_eq!(kind_pattern("/r/run.cast.gz"), "*.cast.gz");
        assert_eq!(kind_pattern("/r/a.gz"), "*.gz");
        assert_eq!(kind_pattern("/r/Makefile"), "Makefile");
        assert_eq!(kind_pattern("/r/.bashrc"), ".bashrc");
        assert_eq!(kind_pattern(r"C:\r\.env.local"), "*.local");
        for opener in [
            Opener::Editor,
            Opener::Preview,
            Opener::Browser,
            Opener::App(App::System),
            Opener::App(App::Command(vec!["code".into(), "{file}".into()])),
            Opener::Terminal(vec!["vd".into(), "{file}".into()]),
        ] {
            let (read, problems) = rules(&[rule_value("*.csv", &opener)]);
            assert!(problems.is_empty(), "{problems:?}");
            assert_eq!(choose(&read, "/r/a.csv", None), opener);
        }
    }

    #[test]
    fn fills_in_file_and_line() {
        let argv = vec!["code".into(), "--goto".into(), "{file}:{line}".into()];
        assert_eq!(
            expand(&argv, "/r/a.rs", Some(12)),
            ["code", "--goto", "/r/a.rs:12"]
        );
        assert_eq!(
            expand(&argv, "/r/a.rs", None),
            ["code", "--goto", "/r/a.rs:1"]
        );
        assert_eq!(
            expand(&argv, "/r/{line}.rs", Some(3)),
            ["code", "--goto", "/r/{line}.rs:3"],
            "a path is passed as it is written"
        );
    }

    #[test]
    fn hands_a_path_over_where_one_reaches_the_desktop() {
        use crate::connection::Target;
        let local = Target::Local {
            program: "herdr".into(),
        };
        assert_eq!(
            handoff(&local, false, "/r/a.csv"),
            Handoff::Path("/r/a.csv".into())
        );
        assert_eq!(handoff(&local, true, "/r/a.csv"), Handoff::Copy);
        let named = Target::Wsl {
            distribution: Some("Ubuntu".into()),
        };
        assert_eq!(
            handoff(&named, false, "/home/u/a.csv"),
            Handoff::Path(r"\\wsl.localhost\Ubuntu\home\u\a.csv".into())
        );
        assert_eq!(
            handoff(&Target::Wsl { distribution: None }, false, "/home/u/a.csv"),
            Handoff::WslDefault("/home/u/a.csv".into())
        );
        let ssh = Target::Ssh {
            destination: "box".into(),
        };
        assert_eq!(handoff(&ssh, false, "/r/a.csv"), Handoff::Copy);
    }

    #[test]
    fn a_file_the_editor_refuses_as_text_is_told_from_other_read_errors() {
        for refused in [
            "file exceeds the 8 MiB text limit; open in external editor",
            "binary file; open in external editor",
            "invalid_params: file is not UTF-8; open in external editor",
        ] {
            assert!(refused_as_text(refused), "{refused}");
        }
        assert!(!refused_as_text("not found: /r/a.txt"));
        assert!(!refused_as_text("permission denied"));
    }

    #[test]
    fn files_the_system_would_run_are_told_from_ones_it_shows() {
        for runs in [
            "/r/setup.exe",
            "/r/a.BAT",
            "/r/x.cmd",
            "/r/i.msi",
            "/r/s.ps1",
            "/r/v.vbs",
        ] {
            assert!(runs_when_opened(runs), "{runs}");
        }
        for shows in ["/r/a.zip", "/r/a.bin", "/r/big.log", "/r/Makefile"] {
            assert!(!runs_when_opened(shows), "{shows}");
        }
    }
}
