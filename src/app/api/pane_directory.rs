//! `pane.directory.list`, `pane.directory.index`, `pane.file.read`,
//! `pane.file.stat`, `pane.directory.open_editor` and `pane.directory.open_file`:
//! the file viewer for panes whose shell runs in a container or over ssh.
//!
//! The app thread only resolves the target pane to a captured
//! [`PaneEnvironment`]; docker and ssh run on a worker that answers the request
//! itself, so a slow remote never blocks the event loop.

use std::sync::mpsc::Sender;
use std::time::Instant;

use crate::api::schema::{
    Method, OpenFileMode, PaneDirectoryOpenFileParams, Request, ResponseResult,
};
use crate::app::App;
use crate::events::{AppEvent, PaneEditorProbeResult};
use crate::offhost::exec::{EnvironmentRunner, Programs};
use crate::offhost::{ops, PaneEnvironment, PaneTarget};
use crate::server::client_shell::{running_pane_off_host_shell, RunningOffHostShell};

use super::responses::{encode_error, encode_success};

type Failure = (&'static str, String);

enum PaneRead {
    List {
        path: Option<String>,
        trust_repository: bool,
    },
    Index {
        path: Option<String>,
        trust_repository: bool,
    },
    File {
        path: String,
        revision: Option<String>,
        poll: bool,
    },
    Stat {
        path: String,
    },
    Write {
        path: String,
        revision: String,
        text: String,
    },
}

impl PaneRead {
    fn poll(&self) -> bool {
        matches!(self, Self::File { poll: true, .. })
    }
}

struct PaneReadJob {
    id: String,
    read: PaneRead,
    target: PaneTarget,
    respond_to: Sender<String>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl PaneReadJob {
    fn run(&self) -> String {
        let deadline = Instant::now() + self.target.environment.deadline_budget(self.read.poll());
        let runner = EnvironmentRunner {
            programs: Programs::system(),
            env: &self.target.environment,
            deadline,
        };
        let location = self.target.environment.location();
        let root = self.target.root.as_deref();
        let result = match &self.read {
            PaneRead::List {
                path,
                trust_repository,
            } => ops::list(&runner, location, root, path.as_deref(), *trust_repository)
                .map(ResponseResult::PaneDirectoryList),
            PaneRead::Index {
                path,
                trust_repository,
            } => ops::index(&runner, location, root, path.as_deref(), *trust_repository)
                .map(ResponseResult::PaneDirectoryIndex),
            PaneRead::File { path, revision, .. } => {
                ops::read(&runner, location, path, revision.as_deref())
                    .map(ResponseResult::PaneFileDocument)
            }
            PaneRead::Stat { path } => {
                ops::stat(&runner, location, path).map(ResponseResult::PaneFileStat)
            }
            PaneRead::Write {
                path,
                revision,
                text,
            } => ops::write(&runner, location, path, revision, text)
                .map(ResponseResult::PaneFileWritten),
        };
        match result {
            Ok(result) => encode_success(self.id.clone(), result),
            Err((code, message)) => encode_error(self.id.clone(), code, message),
        }
    }
}

/// Reads one text file through the pane's container or ssh; blocks until it ends.
pub(super) fn read_off_host_text(
    environment: &PaneEnvironment,
    path: &str,
) -> Result<String, Failure> {
    ensure_platform_supported()?;
    ops::validate_path(path)?;
    let runner = EnvironmentRunner {
        programs: Programs::system(),
        env: environment,
        deadline: Instant::now() + environment.deadline_budget(false),
    };
    ops::read(&runner, environment.location(), path, None).map(|content| content.document.text)
}

pub(super) fn read_off_host_prefix(
    environment: &PaneEnvironment,
    path: &str,
    cap: u64,
) -> Result<Vec<u8>, Failure> {
    ensure_platform_supported()?;
    let runner = EnvironmentRunner {
        programs: Programs::system(),
        env: environment,
        deadline: Instant::now() + environment.deadline_budget(false),
    };
    ops::read_prefix(&runner, path, cap)
}

pub(super) fn ensure_platform_supported() -> Result<(), Failure> {
    if !crate::platform::OFFHOST_FILE_VIEWER_SUPPORTED {
        return Err((
            "platform_unsupported",
            "ssh and container panes are not supported on this host".into(),
        ));
    }
    Ok(())
}

impl App {
    /// Starts a `pane.*` off-host read on a worker. Returns false for any other
    /// method so the caller can keep dispatching it.
    pub(crate) fn handle_deferred_pane_directory_api_request(
        &mut self,
        request: Request,
        respond_to: Sender<String>,
    ) -> bool {
        let Request { id, method } = request;
        match method {
            Method::PaneDirectoryList(params) => {
                self.start_pane_read(
                    id,
                    &params.pane_id,
                    PaneRead::List {
                        path: params.path,
                        trust_repository: params.trust_repository,
                    },
                    respond_to,
                );
            }
            Method::PaneDirectoryIndex(params) => {
                self.start_pane_read(
                    id,
                    &params.pane_id,
                    PaneRead::Index {
                        path: params.path,
                        trust_repository: params.trust_repository,
                    },
                    respond_to,
                );
            }
            Method::PaneFileRead(params) => {
                self.start_pane_read(
                    id,
                    &params.pane_id,
                    PaneRead::File {
                        path: params.path,
                        revision: params.revision,
                        poll: params.poll,
                    },
                    respond_to,
                );
            }
            Method::PaneFileStat(params) => {
                self.start_pane_read(
                    id,
                    &params.pane_id,
                    PaneRead::Stat { path: params.path },
                    respond_to,
                );
            }
            Method::PaneFileWrite(params) => {
                self.start_pane_read(
                    id,
                    &params.pane_id,
                    PaneRead::Write {
                        path: params.path,
                        revision: params.revision,
                        text: params.text,
                    },
                    respond_to,
                );
            }
            Method::PaneDirectoryOpenEditor(params) => {
                self.start_pane_editor_probe(id, params.into(), None, respond_to);
            }
            Method::PaneDirectoryOpenFile(params) => {
                self.start_pane_editor_probe(id, params, None, respond_to);
            }
            Method::PaneDirectoryOpenFileWith(params) => {
                if params.argv.first().is_none_or(String::is_empty) {
                    let _ =
                        respond_to.send(encode_error(id, "invalid_params", "argv needs a program"));
                    return true;
                }
                let open = PaneDirectoryOpenFileParams {
                    pane_id: params.pane_id,
                    path: params.path,
                    line: params.line,
                    mode: OpenFileMode::Editor,
                };
                self.start_pane_editor_probe(id, open, Some(params.argv), respond_to);
            }
            _ => return false,
        }
        true
    }

    fn start_pane_read(
        &mut self,
        id: String,
        pane_id: &str,
        read: PaneRead,
        respond_to: Sender<String>,
    ) {
        let captured = ensure_platform_supported()
            .and_then(|()| self.pane_target(pane_id))
            .and_then(|target| {
                // Rejected here as well as in the worker so a bad path never
                // takes a slot or a round trip.
                match &read {
                    PaneRead::List {
                        path: Some(path), ..
                    }
                    | PaneRead::Index {
                        path: Some(path), ..
                    }
                    | PaneRead::File { path, .. }
                    | PaneRead::Stat { path } => ops::validate_path(path)?,
                    _ => {}
                }
                Ok(target)
            });
        let target = match captured {
            Ok(target) => target,
            Err((code, message)) => {
                let _ = respond_to.send(encode_error(id, code, message));
                return;
            }
        };
        let Some(permit) = self.try_acquire_directory_slot(&id, &respond_to) else {
            return;
        };
        let job = PaneReadJob {
            id,
            read,
            target,
            respond_to,
            _permit: permit,
        };
        let spawned =
            crate::thread_spawn::spawn_named_with("herdr-pane-directory-read", job, |job| {
                let response = job.run();
                let _ = job.respond_to.send(response);
            });
        if let Err((job, err)) = spawned {
            tracing::warn!(err = %err, "failed to spawn pane directory read thread");
            let _ = job.respond_to.send(encode_error(
                job.id.clone(),
                "directory_read_failed",
                format!("could not start the directory read: {err}"),
            ));
        }
    }

    pub(super) fn try_acquire_directory_slot(
        &self,
        id: &str,
        respond_to: &Sender<String>,
    ) -> Option<tokio::sync::OwnedSemaphorePermit> {
        match self.directory_read_slots.clone().try_acquire_owned() {
            Ok(permit) => Some(permit),
            Err(_) => {
                let _ = respond_to.send(encode_error(
                    id.to_owned(),
                    "directory_busy",
                    "too many directory reads are pending; retry shortly",
                ));
                None
            }
        }
    }

    /// The environment, root, and directory of a live off-host pane. Host panes
    /// (including ones that keep off-host metadata while a host shell runs)
    /// are rejected: their files are `directory.*`'s.
    pub(crate) fn pane_target(&self, pane_id: &str) -> Result<PaneTarget, Failure> {
        let (ws_idx, pane) = self
            .parse_pane_id(pane_id)
            .ok_or_else(|| ("pane_not_found", format!("pane not found: {pane_id}")))?;
        if !self.pane_is_live(ws_idx, pane) {
            return Err((
                "pane_not_live",
                format!("pane {pane_id} has no running shell"),
            ));
        }
        let environment = match running_pane_off_host_shell(self, ws_idx, pane) {
            Some(RunningOffHostShell::Container(launch)) => {
                PaneEnvironment::Container(Box::new(launch.clone()))
            }
            Some(RunningOffHostShell::Ssh(launch)) => PaneEnvironment::Ssh(launch.clone()),
            None => {
                return Err((
                    "invalid_params",
                    format!("pane {pane_id} runs on this host; use directory.list and file.read"),
                ))
            }
        };
        let reported = self
            .state
            .runtime_for_pane_in_workspace(&self.terminal_runtimes, ws_idx, pane)
            .and_then(crate::terminal::TerminalRuntime::cwd)
            .and_then(|cwd| cwd.to_str().map(str::to_owned));
        Ok(PaneTarget::resolve(environment, reported))
    }

    fn start_pane_editor_probe(
        &mut self,
        id: String,
        params: PaneDirectoryOpenFileParams,
        run: Option<Vec<String>>,
        respond_to: Sender<String>,
    ) {
        let captured = ensure_platform_supported()
            .and_then(|()| ops::validate_path(&params.path))
            .and_then(|()| self.editor_target(&params.pane_id));
        let target = match captured {
            Ok(target) => target,
            Err((code, message)) => {
                let _ = respond_to.send(encode_error(id, code, message));
                return;
            }
        };
        let Some(permit) = self.try_acquire_directory_slot(&id, &respond_to) else {
            return;
        };
        let event_tx = self.event_tx.clone();
        let job = EditorProbeJob {
            id,
            pane_id: params.pane_id,
            path: params.path,
            line: params.line,
            mode: params.mode,
            run,
            target,
            respond_to,
            _permit: permit,
        };
        let spawned =
            crate::thread_spawn::spawn_named_with("herdr-pane-editor-probe", job, move |job| {
                let deadline = Instant::now() + job.target.environment.deadline_budget(false);
                let runner = EnvironmentRunner {
                    programs: Programs::system(),
                    env: &job.target.environment,
                    deadline,
                };
                let probe = ops::probe_openable(&runner, &job.path, job.mode);
                let _ = event_tx.blocking_send(AppEvent::PaneEditorProbed(Box::new(
                    PaneEditorProbeResult {
                        id: job.id,
                        pane_id: job.pane_id,
                        path: job.path,
                        line: job.line,
                        mode: job.mode,
                        run: job.run,
                        environment: job.target.environment,
                        cwd: job.target.cwd,
                        probe,
                        respond_to: job.respond_to,
                    },
                )));
            });
        if let Err((job, err)) = spawned {
            tracing::warn!(err = %err, "failed to spawn pane editor probe thread");
            let _ = job.respond_to.send(encode_error(
                job.id.clone(),
                "editor_failed",
                format!("could not start the editor: {err}"),
            ));
        }
    }

    /// Like [`Self::pane_target`], and the pane must be the focused one: the
    /// overlay opens over the active workspace's focused pane, as for
    /// `pane.open_editor`.
    fn editor_target(&self, pane_id: &str) -> Result<PaneTarget, Failure> {
        let target = self.pane_target(pane_id)?;
        let (ws_idx, pane) = self
            .parse_pane_id(pane_id)
            .ok_or_else(|| ("pane_not_found", format!("pane not found: {pane_id}")))?;
        let is_focused = self.state.active == Some(ws_idx)
            && self
                .state
                .workspaces
                .get(ws_idx)
                .and_then(crate::workspace::Workspace::focused_pane_id)
                == Some(pane);
        if !is_focused {
            return Err(("stale_pane_target", "pane is no longer focused".to_owned()));
        }
        // Why refuse on the user's own client too: the overlay is a new
        // terminal that carries no protection, so the CLI could read and type
        // into an editor on the protected host through it.
        let protected = self
            .state
            .terminal_id_for_pane(ws_idx, pane)
            .and_then(|terminal| self.state.terminals.get(&terminal))
            .is_some_and(super::protected_hosts::terminal_is_protected);
        if protected {
            return Err((
                super::protected_hosts::ERROR_CODE,
                format!("pane {pane_id} is on a protected ssh host; open files in the pane itself"),
            ));
        }
        Ok(target)
    }

    /// Where the overlay's host process (docker or ssh) starts.
    /// Why not `cwd_for_pane`, the overlay default: for an off-host pane it is a
    /// path in the container or on the remote, which does not exist here.
    fn editor_host_cwd(&self, pane_id: &str) -> Option<std::path::PathBuf> {
        let (ws_idx, pane) = self.parse_pane_id(pane_id)?;
        self.state
            .workspaces
            .get(ws_idx)?
            .active_tab()?
            .host_cwd_for_pane(pane, &self.state.terminals, &self.terminal_runtimes)
    }

    /// Finishes `pane.directory.open_editor` once the probe is back.
    pub(crate) fn handle_pane_editor_probed(&mut self, result: PaneEditorProbeResult) -> bool {
        self.handle_pane_editor_probed_with(result, &Programs::system())
    }

    /// `programs` names the docker and ssh executables the overlay runs, so
    /// tests can substitute fakes without touching the process environment.
    fn handle_pane_editor_probed_with(
        &mut self,
        result: PaneEditorProbeResult,
        programs: &Programs<'_>,
    ) -> bool {
        let PaneEditorProbeResult {
            id,
            pane_id,
            path,
            line,
            mode,
            run,
            environment,
            cwd,
            probe,
            respond_to,
        } = result;
        let response = probe.and_then(|()| {
            let target = self.editor_target(&pane_id)?;
            // The pane may have been replaced by one elsewhere while probing.
            if target.environment != environment {
                return Err((
                    "stale_pane_target",
                    "pane no longer runs in the probed environment".to_owned(),
                ));
            }
            let login = crate::pane::current_target_uses_login_shell(self.state.shell_mode);
            let environment = environment.prepared_for_spawn();
            // Why not always `open_argv`: `pane.directory.open_editor` keeps
            // the exact command it has always run.
            let mut argv = if let Some(run) = &run {
                let run = crate::api::schema::file_with_argv(run, &path, line);
                crate::offhost::editor::run_argv(&environment, cwd.as_deref(), login, &run)
            } else if line.is_none() && mode == OpenFileMode::Editor {
                crate::offhost::editor::editor_argv(&environment, cwd.as_deref(), login, &path)
            } else {
                crate::offhost::editor::open_argv(
                    &environment,
                    cwd.as_deref(),
                    login,
                    &path,
                    line,
                    mode,
                )
            };
            // Both argv builders start with the bare program name.
            if let Some(program) = argv.first_mut() {
                let replacement = match program.as_str() {
                    "docker" => Some(programs.docker),
                    "ssh" => Some(programs.ssh),
                    _ => None,
                };
                if let Some(path) = replacement.and_then(|path| path.to_str()) {
                    *program = path.to_owned();
                }
            }
            let host_cwd = self.editor_host_cwd(&pane_id);
            self.spawn_editor_overlay(&argv, host_cwd)
        });
        let spawned = response.is_ok();
        let _ = respond_to.send(match response {
            Ok(pane) => encode_success(id, ResponseResult::PaneInfo { pane }),
            Err((code, message)) => encode_error(id, code, message),
        });
        spawned
    }
}

struct EditorProbeJob {
    id: String,
    pane_id: String,
    path: String,
    line: Option<std::num::NonZeroU32>,
    mode: OpenFileMode,
    run: Option<Vec<String>>,
    target: PaneTarget,
    respond_to: Sender<String>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

// The tests start workers that spawn `/bin/sh`-style fakes and use Unix paths.
#[cfg(all(test, unix))]
mod tests;
