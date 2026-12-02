//! `herdr-gpui`: a desktop window for a herdr server. The sidebar switches
//! between the spaces (with their agents) and the files of the current
//! space; files open as documents beside the terminals.
//!
//! ```text
//! herdr-gpui [--target local|wsl:<distribution>|<ssh destination>] [--session <name>] [--herdr <program>] [--machine <target>[#<session>]]... [--no-saved-machines]
//! ```

// Why the GUI subsystem: started from Explorer or the Start menu, a console
// program opens a terminal window beside the app, which this app replaces.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod ansi;
mod app;
mod cast;
mod cells;
mod connection;
mod copies;
mod details;
mod download;
mod graphics;
mod input;
mod json_tree;
mod model;
mod notebook;
mod open_with;
mod requests;
mod save;
mod selection;
mod self_update;
mod settings;
mod tabular;
mod terminal;
mod upload;
mod vim;

use gpui::{px, size, AppContext as _, Bounds, WindowBounds, WindowOptions};

struct Options {
    target: String,
    session: String,
    herdr: String,
    font_family: String,
    font_size: f32,
    startup: app::Startup,
    /// More machines, as `<target>` or `<target>#<session>`.
    machines: Vec<String>,
    /// Whether the TUI's saved ssh machines are shown too.
    saved_machines: bool,
}

/// The machines to connect to: the one asked for first, then each
/// `--machine`, then the saved ones not already listed.
fn machine_specs(
    options: &Options,
    saved: Vec<herdr::machines::SavedMachine>,
) -> Result<Vec<app::MachineSpec>, String> {
    let primary = connection::Target::parse(&options.target, &options.herdr)?;
    let mut specs = vec![app::MachineSpec {
        label: primary.label(),
        target: primary,
        session: options.session.clone(),
    }];
    for raw in &options.machines {
        let (target, session) = raw.split_once('#').unwrap_or((raw, "default"));
        let target = connection::Target::parse(target, &options.herdr)?;
        specs.push(app::MachineSpec {
            label: format!("{} · {session}", target.label()),
            target,
            session: session.to_owned(),
        });
    }
    if options.saved_machines {
        for machine in saved {
            let target = connection::Target::Ssh {
                destination: machine.target.clone(),
            };
            let listed = specs
                .iter()
                .any(|spec| spec.target == target && spec.session == machine.session);
            if !listed {
                specs.push(app::MachineSpec {
                    target,
                    session: machine.session,
                    label: machine.label,
                });
            }
        }
    }
    Ok(specs)
}

fn default_font_family() -> &'static str {
    if cfg!(windows) {
        "Cascadia Mono"
    } else if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "DejaVu Sans Mono"
    }
}

const USAGE: &str = "usage: herdr-gpui [--target local|wsl:<distribution>|<ssh destination>] [--session <name>] [--herdr <program>] [--machine <target>[#<session>]]... [--no-saved-machines] [--layer spaces|files] [--open <path>]... [--diff <path>] [--search <text> [--replace <text>]] [--upload <local path>]... [--font <family>] [--font-size <px>]";

fn parse_options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        // Why WSL on Windows: a Windows server has no container or ssh
        // panes, so the window's usual server runs in WSL.
        target: if cfg!(windows) {
            "wsl:".into()
        } else {
            "local".into()
        },
        session: "default".into(),
        herdr: std::env::var("HERDR_GPUI_HERDR").unwrap_or_else(|_| "herdr".into()),
        font_family: default_font_family().into(),
        font_size: 14.0,
        startup: app::Startup::default(),
        machines: Vec::new(),
        saved_machines: true,
    };
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match arg.as_str() {
            "--target" => options.target = value("--target")?,
            "--session" => options.session = value("--session")?,
            "--herdr" => options.herdr = value("--herdr")?,
            "--machine" => options.machines.push(value("--machine")?),
            "--no-saved-machines" => options.saved_machines = false,
            "--font" => options.font_family = value("--font")?,
            "--font-size" => {
                options.font_size = value("--font-size")?
                    .parse()
                    .map_err(|_| "--font-size takes a number".to_owned())?
            }
            "--layer" => {
                options.startup.layer = match value("--layer")?.as_str() {
                    "spaces" => model::Layer::Spaces,
                    "files" => model::Layer::Files,
                    other => return Err(format!("--layer takes spaces or files, not `{other}`")),
                }
            }
            "--open" => options.startup.open.push(value("--open")?),
            "--search" => options.startup.search = Some(value("--search")?),
            "--diff" => options.startup.diff = Some(value("--diff")?),
            "--replace" => options.startup.replace = Some(value("--replace")?),
            "--upload" => options
                .startup
                .upload
                .push(std::path::PathBuf::from(value("--upload")?)),
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument `{other}`\n{USAGE}")),
        }
    }
    Ok(options)
}

fn main() {
    env_logger::init();
    let options = match parse_options(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let saved = if options.saved_machines {
        herdr::machines::saved().unwrap_or_else(|error| {
            log::warn!("saved machines unreadable: {error}");
            Vec::new()
        })
    } else {
        Vec::new()
    };
    let mut machines = match machine_specs(&options, saved) {
        Ok(machines) => machines,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let title = format!("herdr — {}", machines[0].label);
    gpui_platform::application()
        .with_assets(gpui_kit_assets::AllAssets)
        .run(move |cx| {
            gpui_component::init(cx);
            gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
            app::bind_keys(cx);
            let mut font = gpui::font(options.font_family.clone());
            font.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![
                "Noto Sans CJK JP".into(),
                "IPAGothic".into(),
                "Yu Gothic UI".into(),
                "MS Gothic".into(),
            ]));
            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            let title = title.clone();
            let font_size = px(options.font_size);
            let startup = options.startup.clone();
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some(title.into()),
                        ..gpui_component::TitleBar::title_bar_options()
                    }),
                    // Why client decorations: the desktop's frame would sit
                    // above the window's own bar in its own colours.
                    window_decorations: Some(gpui::WindowDecorations::Client),
                    ..gpui_component::TitleBar::window_options()
                },
                move |window, cx| {
                    let app = cx.new(|cx| {
                        app::HerdrApp::new(
                            std::mem::take(&mut machines),
                            font,
                            font_size,
                            startup,
                            window,
                            cx,
                        )
                    });
                    cx.new(|cx| gpui_component::Root::new(app, window, cx))
                },
            );
            if let Err(error) = opened {
                eprintln!("could not open the window: {error}");
                cx.quit();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        parse_options(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn options_default_to_the_default_session() {
        let options = parse(&[]).unwrap();
        assert_eq!(options.session, "default");
        assert_eq!(options.font_size, 14.0);
    }

    #[test]
    fn options_read_target_session_and_font() {
        let options = parse(&[
            "--target",
            "wsl:Ubuntu",
            "--session",
            "work",
            "--font-size",
            "16",
        ])
        .unwrap();
        assert_eq!(options.target, "wsl:Ubuntu");
        assert_eq!(options.session, "work");
        assert_eq!(options.font_size, 16.0);
    }

    #[test]
    fn startup_options_choose_the_layer_files_and_search() {
        let options = parse(&[
            "--layer",
            "files",
            "--open",
            "src/main.rs",
            "--open",
            "/etc/hosts",
            "--search",
            "todo",
        ])
        .unwrap();
        assert_eq!(options.startup.layer, model::Layer::Files);
        assert_eq!(options.startup.open, ["src/main.rs", "/etc/hosts"]);
        assert_eq!(options.startup.search.as_deref(), Some("todo"));
        let options = parse(&["--search", "a", "--replace", "b"]).unwrap();
        assert_eq!(options.startup.replace.as_deref(), Some("b"));
        assert!(parse(&["--layer", "sideways"]).is_err());
    }

    #[test]
    fn upload_options_collect_local_paths_in_order() {
        let options = parse(&["--upload", "a.png", "--upload", "/tmp/dir"]).unwrap();
        assert_eq!(
            options.startup.upload,
            [
                std::path::PathBuf::from("a.png"),
                std::path::PathBuf::from("/tmp/dir")
            ]
        );
        assert!(parse(&["--upload"]).is_err());
    }

    #[test]
    fn machines_are_the_target_then_each_machine_then_new_saved_ones() {
        let options = parse(&[
            "--target",
            "devbox",
            "--session",
            "work",
            "--machine",
            "local#other",
            "--machine",
            "build",
        ])
        .unwrap();
        let saved = vec![
            herdr::machines::SavedMachine {
                label: "Dev".into(),
                target: "devbox".into(),
                session: "work".into(),
            },
            herdr::machines::SavedMachine {
                label: "Gpu".into(),
                target: "gpu-box".into(),
                session: "default".into(),
            },
        ];
        let specs = machine_specs(&options, saved.clone()).unwrap();
        let shown = specs
            .iter()
            .map(|spec| (spec.label.as_str(), spec.session.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            shown,
            [
                ("devbox", "work"),
                ("local · other", "other"),
                ("build · default", "default"),
                ("Gpu", "default")
            ],
            "the saved devbox#work is the target already"
        );
        let only = parse(&["--no-saved-machines"]).unwrap();
        assert_eq!(machine_specs(&only, saved).unwrap().len(), 1);
    }

    #[test]
    fn unknown_arguments_are_rejected() {
        assert!(parse(&["--bogus"]).is_err());
        assert!(parse(&["--session"]).is_err());
    }
}
