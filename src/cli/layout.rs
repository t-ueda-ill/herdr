//! `herdr layout`: lists, prints and checks the screen layouts the terminal
//! and the window draw. Runs locally from the config folder and the plugin
//! registry; no server is needed.

use std::path::{Path, PathBuf};

use crate::api::schema::InstalledPluginInfo;
use crate::screen_layout::model::{BuiltinView, Client, NodeKind, ViewRef, WINDOW_TAKEN_KEYS};
use crate::screen_layout::store::{
    is_builtin_name, read_layout, DEFAULT_NAME, PLUGIN_LAYOUT_MAX_BYTES, PRESET_PREFIX,
};

const USAGE: &str = "usage: herdr layout list\n       herdr layout show <name>\n       herdr layout check <file|name>";

pub(super) fn run_layout_command(args: &[String]) -> std::io::Result<i32> {
    match args {
        [command] if command == "list" => {}
        [command, _] if command == "show" || command == "check" => {}
        [command, ..] if matches!(command.as_str(), "help" | "--help" | "-h") => {
            println!("{USAGE}");
            return Ok(0);
        }
        _ => {
            eprintln!("{USAGE}");
            return Ok(2);
        }
    }
    let config = crate::config::Config::load().config;
    let plugins = enabled_plugins();
    let dir = crate::config::config_dir().join("layouts");
    let sources = Sources {
        config: &config,
        dir: &dir,
        plugins: &plugins,
    };
    match args {
        [command] if command == "list" => {
            print!("{}", list(&sources));
            Ok(0)
        }
        [command, name] if command == "show" => match sources.text_of(name) {
            Ok(text) => {
                print!("{text}");
                if !text.ends_with('\n') {
                    println!();
                }
                Ok(0)
            }
            Err(message) => {
                eprintln!("herdr layout show: {message}");
                Ok(1)
            }
        },
        [_, target] => {
            let path_like = target.contains(std::path::MAIN_SEPARATOR)
                || target.contains('/')
                || target.ends_with(".toml");
            let text = if path_like || Path::new(target).is_file() {
                std::fs::read_to_string(target).map_err(|err| format!("{target}: {err}"))
            } else {
                sources.text_of(target)
            };
            let text = match text {
                Ok(text) => text,
                Err(message) => {
                    eprintln!("herdr layout check: {message}");
                    return Ok(1);
                }
            };
            let report = check(&text, &config, &sources.view_names());
            print!("{}", report.render(target));
            Ok(if report.ok() { 0 } else { 1 })
        }
        _ => {
            eprintln!("{USAGE}");
            Ok(2)
        }
    }
}

fn enabled_plugins() -> Vec<InstalledPluginInfo> {
    crate::persist::plugin_registry::reload_manifests(
        crate::persist::plugin_registry::load(),
        |path, enabled| crate::app::load_plugin_manifest(path, enabled).map_err(|(_, msg)| msg),
    )
    .into_iter()
    // Why also the warnings: the server serves no layout or view of a
    // plugin whose manifest it could not read.
    .filter(|plugin| {
        plugin.enabled
            && !plugin.warnings.iter().any(|warning| {
                warning.starts_with(
                    crate::persist::plugin_registry::MANIFEST_UNAVAILABLE_WARNING_PREFIX,
                )
            })
    })
    .collect()
}

/// Where layouts come from: the built-in one, the files in the layouts
/// folder, and the enabled plugins.
struct Sources<'a> {
    config: &'a crate::config::Config,
    dir: &'a Path,
    plugins: &'a [InstalledPluginInfo],
}

impl Sources<'_> {
    fn files(&self) -> Vec<(String, PathBuf)> {
        let mut files: Vec<(String, PathBuf)> = std::fs::read_dir(self.dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
                    .filter_map(|path| {
                        let name = path.file_stem()?.to_str()?.to_string();
                        // Why skipped: the clients' store skips it too, so
                        // a file named like the built-in layout never
                        // replaces it.
                        (!is_builtin_name(&name)).then_some((name, path))
                    })
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        files
    }

    /// Each plugin layout: its name, its title, its plugin's folder and its
    /// file in that folder.
    fn plugin_layouts(&self) -> Vec<(String, String, PathBuf, String)> {
        let mut layouts = Vec::new();
        for plugin in self.plugins {
            let root = Path::new(&plugin.manifest_path)
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            for layout in &plugin.layouts {
                let name = format!("{}.{}", plugin.plugin_id, layout.id);
                // Why skipped: the clients' store skips it too, since the
                // name is a built-in layout's.
                if is_builtin_name(&name) {
                    continue;
                }
                layouts.push((
                    name,
                    layout.title.clone(),
                    root.clone(),
                    layout.file.clone(),
                ));
            }
        }
        layouts.sort();
        layouts
    }

    /// Each plugin view a layout can name, with its kind and title.
    fn views(&self) -> Vec<(String, String, String)> {
        let mut views = Vec::new();
        for plugin in self.plugins {
            for view in &plugin.views {
                let kind = serde_json::to_value(view.kind)
                    .ok()
                    .and_then(|kind| kind.as_str().map(str::to_string))
                    .unwrap_or_default();
                views.push((
                    format!("{}.{}", plugin.plugin_id, view.id),
                    kind,
                    view.title.clone(),
                ));
            }
        }
        views.sort();
        views
    }

    fn view_names(&self) -> Vec<String> {
        self.views().into_iter().map(|(name, _, _)| name).collect()
    }

    /// The text of the layout `name` draws: the built-in one, a file, or a
    /// plugin's. A file wins over a plugin layout of the same name, as in
    /// the clients.
    fn text_of(&self, name: &str) -> Result<String, String> {
        if name == DEFAULT_NAME {
            return Ok(crate::client::builtin_layout_text(self.config).to_string());
        }
        if let Some((_, text)) = presets().find(|(preset, _)| preset == name) {
            return Ok(text.to_string());
        }
        if let Some((_, path)) = self.files().into_iter().find(|(file, _)| file == name) {
            return std::fs::read_to_string(&path)
                .map_err(|err| format!("{}: {err}", path.display()));
        }
        let Some((_, _, root, file)) = self
            .plugin_layouts()
            .into_iter()
            .find(|(layout, _, _, _)| layout == name)
        else {
            return Err(format!(
                "no layout named {name}; run `herdr layout list` for the names"
            ));
        };
        read_plugin_file(&root, &file).map_err(|message| format!("{name}: {message}"))
    }
}

/// The terminal's other built-in layouts, by their full names.
fn presets() -> impl Iterator<Item = (String, &'static str)> {
    crate::client::builtin_layout_presets()
        .iter()
        .map(|(name, text)| (format!("{PRESET_PREFIX}{name}"), *text))
}

/// Reads a plugin's layout file only from inside its folder, as the server
/// does. Why not the path as named: a manifest could lead out of the folder.
fn read_plugin_file(root: &Path, file: &str) -> Result<String, String> {
    let root = root.canonicalize().map_err(|err| err.to_string())?;
    let file = root
        .join(file)
        .canonicalize()
        .ok()
        .filter(|file| file.starts_with(&root))
        .ok_or("the file is not inside the plugin folder")?;
    let meta = std::fs::metadata(&file).map_err(|err| err.to_string())?;
    if meta.len() > PLUGIN_LAYOUT_MAX_BYTES {
        return Err(format!("larger than {PLUGIN_LAYOUT_MAX_BYTES} bytes"));
    }
    std::fs::read_to_string(&file).map_err(|err| err.to_string())
}

fn list(sources: &Sources<'_>) -> String {
    let mut out = String::new();
    let chosen = sources
        .config
        .ui
        .layout
        .clone()
        .unwrap_or_else(|| DEFAULT_NAME.to_string());
    let mark = |name: &str| if name == chosen { "*" } else { " " };
    out.push_str("layouts (* is [ui] layout):\n");
    out.push_str(&format!(
        "{} {DEFAULT_NAME}\tbuilt-in\n",
        mark(DEFAULT_NAME)
    ));
    for (name, text) in presets() {
        let title = crate::screen_layout::parse::parse_layout(text)
            .ok()
            .and_then(|layout| layout.title)
            .unwrap_or_default();
        out.push_str(&format!("{} {name}\tbuilt-in \"{title}\"\n", mark(&name)));
    }
    let files = sources.files();
    for (name, path) in &files {
        out.push_str(&format!("{} {name}\tfile {}\n", mark(name), path.display()));
    }
    for (name, title, _, _) in sources.plugin_layouts() {
        // Why left out: a file of the same name is what the clients draw.
        if files.iter().any(|(file, _)| *file == name) {
            continue;
        }
        out.push_str(&format!("{} {name}\tplugin \"{title}\"\n", mark(&name)));
    }
    out.push_str(&format!(
        "\nthe terminal's layouts folder: {}\n\nbuilt-in views (terminal = TUI, window = herdr-gpui):\n",
        sources.dir.display()
    ));
    for view in BuiltinView::ALL {
        let drawn: Vec<&str> = [("terminal", Client::Terminal), ("window", Client::Window)]
            .into_iter()
            .filter(|(_, client)| view.drawn_by(*client))
            .map(|(name, _)| name)
            .collect();
        out.push_str(&format!(
            "  {}\t{}\n",
            ViewRef::Builtin(view).name(),
            drawn.join(", ")
        ));
    }
    out.push_str("\nplugin views:\n");
    out.push_str(&format!(
        "  {}\tboard \"Agent board\" (the server's own)\n",
        crate::screen_layout::model::SERVER_BOARD_VIEW
    ));
    let views = sources.views();
    if views.is_empty() {
        out.push_str("  (none; enable a plugin with views)\n");
    }
    for (name, kind, title) in views {
        out.push_str(&format!("  {name}\t{kind} \"{title}\"\n"));
    }
    out
}

/// What each client makes of a layout.
#[derive(Debug, PartialEq, Eq)]
struct Report {
    terminal: Result<ClientReport, String>,
    window: Result<ClientReport, String>,
    /// Plugin views the layout names that no enabled plugin offers.
    unknown_views: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct ClientReport {
    left_out: Vec<String>,
    keys_taken: Vec<String>,
}

impl Report {
    fn ok(&self) -> bool {
        self.terminal.is_ok() && self.window.is_ok()
    }

    fn render(&self, label: &str) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "{label}: {}\n",
            if self.ok() { "ok" } else { "error" }
        ));
        for (client, report) in [("terminal", &self.terminal), ("window", &self.window)] {
            match report {
                Err(error) => out.push_str(&format!(
                    "  {client}: error: {}\n",
                    error.replace('\n', "\n    ")
                )),
                Ok(report) => {
                    out.push_str(&format!("  {client}: reads it"));
                    if !report.left_out.is_empty() {
                        out.push_str(&format!("; leaves out {}", report.left_out.join(", ")));
                    }
                    if !report.keys_taken.is_empty() {
                        out.push_str(&format!(
                            "; keys kept by [keys]: {}",
                            report.keys_taken.join(", ")
                        ));
                    }
                    out.push('\n');
                }
            }
        }
        if !self.unknown_views.is_empty() {
            out.push_str(&format!(
                "  warning: no enabled plugin offers {}; they draw as unavailable\n",
                self.unknown_views.join(", ")
            ));
        }
        out
    }
}

fn check(text: &str, config: &crate::config::Config, views: &[String]) -> Report {
    let terminal = read_layout(text, Client::Terminal, &[]).map(|layout| {
        let (left_out, keys_taken) = crate::client::terminal_layout_report(&layout, config);
        ClientReport {
            left_out,
            keys_taken,
        }
    });
    let window = read_layout(text, Client::Window, WINDOW_TAKEN_KEYS).map(|layout| ClientReport {
        left_out: layout.left_out(Client::Window),
        keys_taken: Vec::new(),
    });
    let mut unknown_views: Vec<String> = crate::screen_layout::parse::parse_layout(text)
        .map(|layout| {
            layout
                .every_node()
                .into_iter()
                .filter_map(|node| match &node.kind {
                    NodeKind::Slot(view, _) => Some(view),
                    _ => None,
                })
                .chain(layout.window.backdrop.as_ref())
                .filter(|view| matches!(view, ViewRef::Plugin { .. }))
                .map(ViewRef::name)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|view| !views.contains(view))
        .filter(|view| view != crate::screen_layout::model::SERVER_BOARD_VIEW)
        .collect();
    unknown_views.sort();
    unknown_views.dedup();
    Report {
        terminal,
        window,
        unknown_views,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"title = "Review"

[root]
type = "row"
children = [
  { view = "builtin:spaces", size = { cells = 24 } },
  { view = "builtin:main" },
  { view = "ex.queue", size = { cells = 30 } },
]
"#;

    fn config() -> crate::config::Config {
        crate::config::Config::default()
    }

    #[test]
    fn a_layout_both_clients_read_checks_ok_and_names_a_missing_plugin_view() {
        let report = check(GOOD, &config(), &[]);
        assert!(report.ok());
        assert_eq!(report.unknown_views, vec!["ex.queue".to_string()]);
        let text = report.render("review.toml");
        assert!(text.starts_with("review.toml: ok\n"), "{text}");
        assert!(
            text.contains("warning: no enabled plugin offers ex.queue"),
            "{text}"
        );
        let known = check(GOOD, &config(), &["ex.queue".to_string()]);
        assert!(known.unknown_views.is_empty());
        let board = check(&GOOD.replace("ex.queue", "herdr.board"), &config(), &[]);
        assert!(board.unknown_views.is_empty(), "the server makes it");
    }

    #[test]
    fn a_backdrop_no_plugin_offers_is_named_too() {
        let text = format!("{GOOD}\n[window]\nbackdrop = \"ex.sky\"\n");
        let report = check(&text, &config(), &["ex.queue".to_string()]);
        assert_eq!(report.unknown_views, vec!["ex.sky".to_string()]);
    }

    #[test]
    fn the_skills_example_layout_reads_in_both_clients() {
        let skill = crate::integration::skill::HERDR_SKILL;
        let section = skill
            .split("## Write a screen layout")
            .nth(1)
            .expect("the skill has the layout section");
        let example = section
            .split("```toml\n")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .expect("the section has a TOML example");
        let report = check(example, &config(), &["example.gallery.prs".to_string()]);
        assert!(report.ok(), "{}", report.render("skill"));
        assert!(report.unknown_views.is_empty());
    }

    #[test]
    fn a_broken_layout_fails_with_the_parsers_reason_for_each_client() {
        let report = check("[root]\ntype = \"row\"\n", &config(), &[]);
        assert!(!report.ok());
        let text = report.render("broken.toml");
        assert!(text.starts_with("broken.toml: error\n"), "{text}");
        assert!(text.contains("  terminal: error: "), "{text}");
        assert!(text.contains("  window: error: "), "{text}");
    }

    #[test]
    fn each_client_says_what_it_leaves_out_and_which_keys_the_shell_keeps() {
        let text = GOOD.replace(
            "{ view = \"builtin:main\" },",
            "{ view = \"builtin:main\" },\n  { view = \"builtin:agents\" },",
        ) + "\n[[overlays]]\nid = \"page\"\nroot = { view = \"ex.queue\" }\n\n[prefix_keys]\n\"c\" = \"overlay:page\"\n";
        let report = check(&text, &config(), &[]);
        let window = report.window.as_ref().expect("window reads it");
        assert_eq!(window.left_out, vec!["builtin:agents".to_string()]);
        let terminal = report.terminal.as_ref().expect("terminal reads it");
        // Why `c`: the default `[keys]` opens a new tab with it.
        assert_eq!(terminal.keys_taken, vec!["prefix c".to_string()]);
    }

    #[test]
    fn show_and_list_find_the_built_in_layout_files_and_plugin_layouts() {
        let dir = std::env::temp_dir().join(format!(
            "herdr-layout-cli-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let layouts = dir.join("layouts");
        let plugin = dir.join("plugin");
        std::fs::create_dir_all(&layouts).expect("layouts");
        std::fs::create_dir_all(&plugin).expect("plugin");
        std::fs::write(layouts.join("review.toml"), GOOD).expect("file");
        std::fs::write(layouts.join("default.toml"), GOOD).expect("shadow file");
        std::fs::write(layouts.join("herdr.focus.toml"), GOOD).expect("shadow preset");
        std::fs::write(plugin.join("side.toml"), GOOD).expect("plugin file");
        std::fs::write(dir.join("outside.toml"), GOOD).expect("outside file");
        let mut info: InstalledPluginInfo = serde_json::from_value(serde_json::json!({
            "plugin_id": "ex",
            "name": "Example",
            "version": "0.1.0",
            "min_herdr_version": "0.9.0",
            "manifest_path": plugin.join("herdr-plugin.toml").display().to_string(),
            "plugin_root": plugin.display().to_string(),
            "enabled": true,
            "source": { "kind": "local" },
        }))
        .expect("plugin info");
        info.layouts = vec![
            crate::api::schema::PluginManifestLayout {
                id: "side".into(),
                title: "Side".into(),
                file: "side.toml".into(),
            },
            crate::api::schema::PluginManifestLayout {
                id: "escape".into(),
                title: "Escape".into(),
                file: "../outside.toml".into(),
            },
        ];
        let config = config();
        let plugins = [info];
        let sources = Sources {
            config: &config,
            dir: &layouts,
            plugins: &plugins,
        };
        let listed = list(&sources);
        let focus = sources.text_of("herdr.focus");
        let shown = (
            sources.text_of(DEFAULT_NAME),
            sources.text_of("review"),
            sources.text_of("ex.side"),
            sources.text_of("nope"),
            sources.text_of("ex.escape"),
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(listed.contains("* default\tbuilt-in"), "{listed}");
        assert!(!listed.contains("default\tfile"), "{listed}");
        assert!(
            listed.contains("  herdr.focus\tbuilt-in \"Focus\""),
            "{listed}"
        );
        assert!(!listed.contains("herdr.focus\tfile"), "{listed}");
        assert!(focus.expect("built-in focus").contains("title = \"Focus\""));
        assert!(listed.contains("  review\tfile "), "{listed}");
        assert!(listed.contains("  ex.side\tplugin \"Side\""), "{listed}");
        assert!(listed.contains("  builtin:agents\tterminal\n"), "{listed}");
        assert!(listed.contains("  builtin:title_bar\twindow\n"), "{listed}");
        assert!(shown.0.expect("built-in").contains("builtin:sidebar"));
        assert_eq!(shown.1.expect("file"), GOOD);
        assert_eq!(shown.2.expect("plugin"), GOOD);
        assert!(shown.3.expect_err("missing").contains("herdr layout list"));
        assert!(shown
            .4
            .expect_err("outside")
            .contains("not inside the plugin folder"));
    }
}
