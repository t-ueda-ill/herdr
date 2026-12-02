//! Opening a file in an application on this desktop, for `app` rules: the
//! file's own path when this desktop reaches it, else (later) a copy.
use std::process::{Command, Stdio};
use std::time::Duration;

use gpui::{Context, Window};

use super::*;
use crate::open_with::{App as DesktopApp, Handoff};

/// How long a started application is watched for an early failure. Why
/// this long: a missing DLL or a bad argument ends a program at once,
/// while a launcher such as `cmd /c code` ends well inside it with success.
const EARLY_EXIT: Duration = Duration::from_secs(2);
const EARLY_EXIT_STEP: Duration = Duration::from_millis(100);

impl HerdrApp {
    pub(super) fn open_in_app(
        &mut self,
        path: String,
        app: DesktopApp,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.model.files.selected = Some(path.clone());
        self.refresh_details();
        let workspace = self
            .model
            .document(&path)
            .and_then(|document| document.workspace_id.clone())
            .or_else(|| self.model.files.workspace_id.clone());
        let off_host = workspace.as_deref().is_some_and(|workspace| {
            self.model
                .snapshot
                .as_ref()
                .and_then(|snapshot| requests::off_host_pane(snapshot, workspace))
                .is_some()
        });
        match crate::open_with::handoff(&self.link().target, off_host, &path) {
            Handoff::Path(file) => self.launch(path, file, app, line, cx),
            Handoff::WslDefault(file) => {
                let mut command = Command::new("wsl.exe");
                command
                    .args(["--exec", "wslpath", "-w"])
                    .arg(&file)
                    .stdin(Stdio::null());
                crate::connection::hide_console(&mut command);
                let task = cx.background_spawn(async move { command.output() });
                cx.spawn_in(window, async move |this, cx| {
                    let output = task.await;
                    let _ = this.update(cx, |this, cx| match output {
                        Ok(output) if output.status.success() => {
                            let windows = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                            this.launch(path, windows, app, line, cx);
                        }
                        Ok(output) => {
                            let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                            this.open_failed(&path, "wslpath -w", &error, cx);
                        }
                        Err(error) => {
                            this.open_failed(&path, "wsl.exe", &error.to_string(), cx);
                        }
                    });
                })
                .detach();
            }
            Handoff::Copy => match workspace {
                Some(workspace) => self.open_copy(path, app, line, workspace, off_host, cx),
                None => {
                    self.model.status = "no space to copy the file from".into();
                    cx.notify();
                }
            },
        }
    }

    /// Starts `app` on `file`, the desktop's path of `path`, and reports a
    /// start that fails or ends badly at once.
    pub(super) fn launch(
        &mut self,
        path: String,
        file: String,
        app: DesktopApp,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let shown = self.shown_path(&path);
        let argv = match app {
            DesktopApp::System => {
                cx.open_with_system(std::path::Path::new(&file));
                self.model.status = format!("opened {shown} with the system's app");
                cx.notify();
                return;
            }
            DesktopApp::Command(argv) => crate::open_with::expand(&argv, &file, line),
        };
        let Some((program, args)) = argv.split_first() else {
            return;
        };
        let line_shown = argv.join(" ");
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::connection::hide_console(&mut command);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                self.open_failed(&path, &line_shown, &error.to_string(), cx);
                return;
            }
        };
        self.model.status = format!("opening {shown} with {program}…");
        cx.notify();
        let program = program.clone();
        cx.spawn(async move |this, cx| {
            let mut waited = Duration::ZERO;
            let ended = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break Some(status),
                    Ok(None) if waited < EARLY_EXIT => {
                        cx.background_executor().timer(EARLY_EXIT_STEP).await;
                        waited += EARLY_EXIT_STEP;
                    }
                    _ => break None,
                }
            };
            if ended.is_none() {
                // Why a thread: the application runs on after this, and
                // waiting for it reaps it once it ends.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            let _ = this.update(cx, |this, cx| match ended {
                Some(status) if !status.success() => {
                    this.open_failed(&path, &line_shown, &format!("it ended with {status}"), cx);
                }
                _ => {
                    this.model.status = format!("opened {shown} with {program}");
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Runs `argv` on `path` where the file is, over the space's pane, as
    /// the terminal's editor opens.
    pub(super) fn open_in_terminal(
        &mut self,
        path: String,
        argv: Vec<String>,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let request = self
            .model
            .files
            .workspace_id
            .as_deref()
            .and_then(|workspace| {
                self.model.snapshot.as_ref().and_then(|snapshot| {
                    requests::open_file_with(snapshot, workspace, &path, line, &argv)
                })
            });
        match request {
            Some((name, method)) if self.supports(name) => {
                self.model.main = Some(MainTab::Terminals);
                self.request(method, Pending::OpenedWith(path, argv.join(" ")));
            }
            Some(_) => {
                self.open_failed(
                    &path,
                    &argv.join(" "),
                    "this server cannot run a command on a file; update herdr there",
                    cx,
                );
            }
            None => self.model.status = "no pane to run the command in".into(),
        }
        cx.notify();
    }

    /// Tells that `path` did not open with `command`, with a way to open it
    /// in the built-in editor instead. Why not switch by itself: the user
    /// asked for that application, and a silent switch would hide the fault.
    pub(super) fn open_failed(
        &mut self,
        path: &str,
        command: &str,
        error: &str,
        cx: &mut Context<Self>,
    ) {
        self.model.status = format!("could not open {}", self.shown_path(path));
        self.toasts.push(crate::model::Toast {
            title: format!("could not open {}", self.shown_path(path)),
            body: Some(format!("{command}\n{error}")),
            machine: self.active,
            pane_id: None,
            editor_path: Some(path.to_owned()),
            at: std::time::Instant::now(),
        });
        cx.notify();
    }
}
