//! `herdr-gpui`: a desktop window for a herdr server. The sidebar switches
//! between the spaces (with their agents) and the files of the current
//! space; files open as documents beside the terminals.
//!
//! ```text
//! herdr-gpui [--target local|wsl:<distribution>|<ssh destination>] [--session <name>] [--herdr <program>]
//! ```

// Why the GUI subsystem: started from Explorer or the Start menu, a console
// program opens a terminal window beside the app, which this app replaces.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod cells;
mod connection;
mod download;
mod input;
mod model;
mod requests;
mod selection;
mod terminal;
mod upload;

use gpui::{px, size, AppContext as _, Bounds, WindowBounds, WindowOptions};

struct Options {
    target: String,
    session: String,
    herdr: String,
    font_family: String,
    font_size: f32,
    startup: app::Startup,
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

const USAGE: &str = "usage: herdr-gpui [--target local|wsl:<distribution>|<ssh destination>] [--session <name>] [--herdr <program>] [--layer spaces|files] [--open <path>]... [--diff <path>] [--search <text> [--replace <text>]] [--upload <local path>]... [--font <family>] [--font-size <px>]";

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
    let target = match connection::Target::parse(&options.target, &options.herdr) {
        Ok(target) => target,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    gpui_platform::application().run(move |cx| {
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
        let title = format!("herdr — {}", target.label());
        let session = options.session.clone();
        let font_size = px(options.font_size);
        let startup = options.startup.clone();
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                let app = cx.new(|cx| {
                    app::HerdrApp::new(
                        target.clone(),
                        session.clone(),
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
    fn unknown_arguments_are_rejected() {
        assert!(parse(&["--bogus"]).is_err());
        assert!(parse(&["--session"]).is_err());
    }
}
