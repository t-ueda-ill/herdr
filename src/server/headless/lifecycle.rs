use super::*;

const LIVE_HANDOFF_RESPONSE_WRITE_TIMEOUT: Duration = Duration::from_secs(6);

pub(super) fn wait_for_live_handoff_response_write(
    response_write_complete: Option<std::sync::mpsc::Receiver<()>>,
) {
    let Some(response_write_complete) = response_write_complete else {
        return;
    };

    match response_write_complete.recv_timeout(LIVE_HANDOFF_RESPONSE_WRITE_TIMEOUT) {
        Ok(()) => {}
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            warn!("timed out waiting for live handoff response write; old server exiting");
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            warn!("live handoff response writer disconnected; old server exiting");
        }
    }
}

impl HeadlessServer {
    #[cfg(unix)]
    pub(super) fn perform_live_handoff(
        &mut self,
        params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        info!("starting live handoff");
        let import_exe = params.import_exe.as_deref().map(std::path::PathBuf::from);
        let socket_path = crate::server::handoff::handoff_socket_path();
        let token = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let listener = match crate::server::handoff::bind_listener(&socket_path) {
            Ok(listener) => listener,
            Err(err) => {
                self.handoff_in_progress = false;
                return Err(err);
            }
        };

        // Why before the pane map: the wait handles events, which can open
        // or close panes.
        self.app.settle_result_captures();
        let pane_by_terminal = handoff_panes(&self.app.state);

        self.handoff_in_progress = true;
        self.abort_transfers(Duration::from_secs(2));
        self.disconnect_all_clients_for_handoff();
        let _ = reject_pending_client_connections(&self.client_listener);

        let mut paused_terminal_ids = Vec::new();
        for terminal_id in pane_by_terminal.keys() {
            if let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) {
                if let Err(err) = runtime.pause_handoff_reader(Duration::from_secs(2)) {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(err);
                }
                paused_terminal_ids.push(terminal_id.clone());
            }
        }

        let snapshot = crate::persist::capture(
            &self.app.state.workspaces,
            &self.app.state.terminals,
            &self.app.terminal_runtimes,
            self.app.state.active,
            self.app.state.selected,
        );
        // Why through the file: the replacement server reads it at start.
        // Why roll back on failure: a stale file could make the replacement
        // send a queued prompt that this server already sent.
        if let Err(err) = self.app.save_tasks_for_handoff() {
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }

        self.app.verify.close();

        let offhost_history = handoff_offhost_history(
            &snapshot,
            &self.app.state,
            &self.app.terminal_runtimes,
            &pane_by_terminal,
        );

        let mut handoff_entries = Vec::new();
        for (terminal_id, runtime) in self.app.terminal_runtimes.iter() {
            let Some(pane_id) = pane_by_terminal.get(terminal_id).copied() else {
                continue;
            };
            let mut handoff_runtime = runtime.handoff_runtime_state(pane_id);
            if let Some(terminal) = self.app.state.terminals.get(terminal_id) {
                handoff_runtime.agent_state = terminal.handoff_agent_state();
                handoff_runtime.program_status =
                    terminal.handoff_program_status(runtime.latest_program_status_report());
            }
            let has_agent_session = self
                .app
                .state
                .terminals
                .get(terminal_id)
                .is_some_and(|terminal| terminal.persisted_agent_session.is_some());
            if !has_agent_session {
                handoff_runtime.initial_history_ansi = runtime.handoff_history_ansi();
            }
            handoff_entries.push((terminal_id.clone(), handoff_runtime));
        }

        let panes = handoff_entries
            .iter()
            .map(|(_, runtime)| runtime.clone())
            .collect();
        let mut manifest = crate::server::handoff::manifest_for(
            snapshot,
            panes,
            params.expected_protocol,
            params.expected_version,
            self.api_window_title.clone(),
            self.host_shutdown_intent.get(),
        );
        manifest.offhost_history = offhost_history;
        let mut import_child = match crate::server::handoff::spawn_handoff_import(
            import_exe.as_deref(),
            &socket_path,
            &token,
        ) {
            Ok(child) => child,
            Err(err) => {
                self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                return Err(err);
            }
        };
        let child_pid = import_child.id();
        info!(pid = child_pid, socket = %socket_path.display(), "spawned handoff import server");

        let mut fds = Vec::new();
        let duplicate_result = (|| {
            for (terminal_id, _) in &handoff_entries {
                let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) else {
                    continue;
                };
                fds.push(runtime.duplicate_handoff_fd()?);
            }
            Ok::<(), io::Error>(())
        })();
        if let Err(err) = duplicate_result {
            for fd in fds {
                let _ = unsafe { libc::close(fd) };
            }
            crate::server::handoff::cleanup_failed_import_child(&mut import_child);
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }

        let mut stream = match crate::server::handoff::accept_and_validate_on(
            listener,
            &socket_path,
            &token,
            &manifest,
        ) {
            Ok(stream) => stream,
            Err(err) => {
                for fd in fds {
                    let _ = unsafe { libc::close(fd) };
                }
                crate::server::handoff::cleanup_failed_import_child(&mut import_child);
                self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                return Err(err);
            }
        };

        let send_result = crate::server::handoff::send_fds_and_wait_restored(&mut stream, &fds);
        for fd in fds {
            let _ = unsafe { libc::close(fd) };
        }
        if let Err(err) = send_result {
            crate::server::handoff::cleanup_failed_import_child(&mut import_child);
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }

        if let Some(api_server) = &self.api_server {
            let _ = api_server.remove_socket_file_if_owned();
        } else {
            let _ = std::fs::remove_file(crate::api::socket_path());
        }
        let _ = remove_socket_file_if_owned(&self.client_socket_path, &self.client_socket_identity);
        if let Err(err) = crate::server::handoff::wait_ready(&mut stream) {
            crate::server::handoff::cleanup_failed_import_child(&mut import_child);
            match self.wait_then_restore_public_sockets_after_failed_handoff() {
                Ok(()) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                }
                Err(restore_err) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(io::Error::other(format!(
                        "handoff replacement server did not become ready: {err}; old server could not restore public sockets: {restore_err}"
                    )));
                }
            }
            return Err(io::Error::other(format!(
                "handoff replacement server did not become ready: {err}"
            )));
        }
        if let Err(err) = crate::server::handoff::report_committed(&mut stream) {
            crate::server::handoff::cleanup_failed_import_child(&mut import_child);
            match self.wait_then_restore_public_sockets_after_failed_handoff() {
                Ok(()) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                }
                Err(restore_err) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(io::Error::other(format!(
                        "handoff replacement server was ready, but commit failed: {err}; old server could not restore public sockets: {restore_err}"
                    )));
                }
            }
            return Err(err);
        }

        for (terminal_id, runtime) in self.app.terminal_runtimes.drain_for_handoff() {
            if !pane_by_terminal.contains_key(&terminal_id) {
                continue;
            }
            debug!(terminal = %terminal_id, "preserving pane runtime for handoff");
            runtime.preserve_for_handoff();
        }
        crate::server::handoff::wait_owned_ack(&mut stream);

        Ok(())
    }

    pub(super) fn finish_live_handoff_shutdown(&mut self) {
        self.shutting_down = true;
        self.app.state.should_quit = true;
        self.app.policy.persist_session = false;
        info!("live handoff completed; old server exiting");
    }

    #[cfg(not(unix))]
    pub(super) fn perform_live_handoff(
        &mut self,
        _params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        Err(io::Error::other("live handoff is only supported on Unix"))
    }

    #[cfg(unix)]
    fn restore_public_sockets_after_failed_handoff(&mut self) -> io::Result<()> {
        let api_tx = self
            .api_tx
            .clone()
            .ok_or_else(|| io::Error::other("cannot restore api socket without api sender"))?;
        let api_server = api::start_server_with_stop_control(
            api_tx,
            self.app.event_hub.clone(),
            self.server_stop.clone(),
        )?;

        let client_path = client_socket_path();
        prepare_socket_path(&client_path)?;
        let listener = bind_local_listener(&client_path)?;
        restrict_socket_permissions(&client_path)?;
        let client_socket_identity = socket_file_identity(&client_path)?;
        listener.set_nonblocking(ListenerNonblockingMode::Accept)?;

        self.api_server = Some(api_server);
        self.client_listener = listener;
        self.client_socket_path = client_path;
        self.client_socket_identity = client_socket_identity;
        Ok(())
    }

    #[cfg(unix)]
    fn wait_then_restore_public_sockets_after_failed_handoff(&mut self) -> io::Result<()> {
        let timeout = crate::server::handoff::COMMIT_TIMEOUT + Duration::from_secs(2);
        wait_for_old_public_sockets_to_close(timeout)?;
        self.restore_public_sockets_after_failed_handoff()
    }

    #[cfg(unix)]
    fn rollback_handoff_before_commit(
        &mut self,
        socket_path: &Path,
        paused_terminal_ids: &[crate::terminal::TerminalId],
    ) {
        for terminal_id in paused_terminal_ids {
            if let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) {
                runtime.set_handoff_reader_paused(false);
            }
        }
        self.handoff_in_progress = false;
        self.app.resume_task_saving();
        self.app.verify.reopen();
        let _ = std::fs::remove_file(socket_path);
    }

    #[cfg(unix)]
    pub(super) fn nudge_handoff_panes_on_first_client_attach(&mut self) {
        if !self.pending_handoff_repaint_nudge {
            return;
        }
        self.pending_handoff_repaint_nudge = false;
        self.app
            .terminal_runtimes
            .nudge_child_redraw_after_handoff();
    }

    #[cfg(not(unix))]
    pub(super) fn nudge_handoff_panes_on_first_client_attach(&mut self) {}
    /// Initiates graceful shutdown.
    pub(super) fn initiate_shutdown(&mut self) {
        if self.shutting_down {
            return;
        }
        let reason = if self.host_shutdown_requested.load(Ordering::Acquire) {
            ShutdownReason::HostShutdown
        } else {
            self.server_stop
                .take_reason()
                .unwrap_or(ShutdownReason::Unknown)
        };
        info!(%reason, "server shutdown initiated");
        self.shutting_down = true;
        self.abort_transfers(Duration::from_secs(2));

        // Clear client-local host graphics, then send ServerShutdown to all connected clients.
        let shutdown_msg = ServerMessage::ServerShutdown {
            reason: Some("server is shutting down".to_owned()),
        };
        self.send_to_all_clients(shutdown_msg);

        // Give client writer threads a moment to flush the shutdown message.
        // A short sleep ensures the message is written to the socket before
        // we close the connections.
        std::thread::sleep(Duration::from_millis(50));

        // Signal the main loop to exit.
        self.should_quit.store(true, Ordering::Release);
        self.app.state.should_quit = true;
    }

    /// Completes the shutdown sequence: send ServerShutdown to clients,
    /// close client connections, remove socket files, and clean up.
    pub(super) async fn complete_shutdown(&mut self) -> io::Result<()> {
        info!("completing server shutdown");
        self.reject_late_client_connections().await;

        // Send ServerShutdown to all remaining clients.
        if !self.clients.is_empty() {
            let shutdown_msg = ServerMessage::ServerShutdown {
                reason: Some("server is shutting down".to_owned()),
            };
            self.send_to_all_clients(shutdown_msg);

            // Give writer threads a moment to flush before closing.
            std::thread::sleep(Duration::from_millis(50));
        }

        // Reject only the requests already queued when shutdown reached cleanup.
        self.reject_queued_api_requests_for_shutdown();

        // Close all client connections.
        let (staged_files, off_host_files) = super::take_staged_clipboard_files(&mut self.clients);
        crate::server::clipboard_image::remove_files(staged_files);
        // Why not wait for it: a hung docker daemon or ssh master must not
        // stall shutdown, and the off-host age sweep removes anything this misses.
        crate::server::clipboard_image::remove_off_host_files(off_host_files);
        self.app.remove_assist_contexts();

        // Remove socket files.
        self.cleanup_sockets()?;

        Ok(())
    }

    /// Removes socket files created by the server.
    pub(super) fn cleanup_sockets(&self) -> io::Result<()> {
        if let Err(err) =
            remove_socket_file_if_owned(&self.client_socket_path, &self.client_socket_identity)
        {
            if err.kind() != io::ErrorKind::NotFound {
                warn!(
                    path = %self.client_socket_path.display(),
                    err = %err,
                    "failed to remove client socket on shutdown"
                );
            }
        }
        Ok(())
    }
}

/// The panes whose runtimes the replacement server imports.
///
/// Why not a disconnected container or ssh pane: its process has exited, so
/// there is no PTY to hand over. The replacement restores it like a cold
/// restore, which connects it again.
#[cfg(unix)]
fn handoff_panes(state: &crate::app::AppState) -> HashMap<crate::terminal::TerminalId, u32> {
    let mut pane_by_terminal = HashMap::new();
    for ws in &state.workspaces {
        for tab in &ws.tabs {
            for (pane_id, pane) in &tab.panes {
                // A pending connection has no runtime yet; its screen lives in
                // the pending connect and travels with the off-host history.
                let has_no_pty =
                    state
                        .terminals
                        .get(&pane.attached_terminal_id)
                        .is_some_and(|terminal| {
                            terminal.disconnected.is_some()
                                || terminal.pending_offhost_connect.is_some()
                        });
                if !has_no_pty {
                    pane_by_terminal.insert(pane.attached_terminal_id.clone(), pane_id.raw());
                }
            }
        }
    }
    pane_by_terminal
}

/// The screens of the panes [`handoff_panes`] leaves out, so the replacement
/// reconnects them with the output that explains why they disconnected.
#[cfg(unix)]
fn handoff_offhost_history(
    snapshot: &crate::persist::SessionSnapshot,
    state: &crate::app::AppState,
    terminal_runtimes: &crate::terminal::TerminalRuntimeRegistry,
    handed_over: &HashMap<crate::terminal::TerminalId, u32>,
) -> Option<crate::persist::SessionHistorySnapshot> {
    let history = crate::persist::capture_history_where(
        snapshot,
        &state.workspaces,
        &state.terminals,
        terminal_runtimes,
        |terminal_id| !handed_over.contains_key(terminal_id),
    );
    // The manifest travels as one line with a size cap, so each screen keeps
    // only the tail a live pane's replay keeps.
    let mut history = history;
    for tab in history
        .workspaces
        .iter_mut()
        .flat_map(|workspace| &mut workspace.tabs)
    {
        tab.panes.retain(|_, pane| {
            pane.ansi = crate::pane::truncate_handoff_history(
                std::mem::take(&mut pane.ansi),
                crate::server::handoff::MAX_REPLAY_BYTES_PER_PANE,
            );
            pane.lines = pane.ansi.lines().count();
            !pane.ansi.is_empty()
        });
    }
    history
        .workspaces
        .iter()
        .flat_map(|workspace| &workspace.tabs)
        .any(|tab| !tab.panes.is_empty())
        .then_some(history)
}

#[cfg(unix)]
pub(super) fn wait_for_old_public_sockets_to_close(timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let api_socket = api::socket_path();
    let client_socket = client_socket_path();
    while Instant::now() < deadline {
        let api_open = api_socket.exists() && crate::ipc::connect_local_stream(&api_socket).is_ok();
        let client_open =
            client_socket.exists() && crate::ipc::connect_local_stream(&client_socket).is_ok();
        if !api_open && !client_open {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "old server sockets did not close before handoff import bind",
    ))
}

// Why Unix-only: live handoff passes PTY file descriptors, which Windows lacks.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_disconnected_pane_is_left_for_the_replacement_to_reconnect() {
        let mut state = crate::app::AppState::test_new();
        let mut workspace = crate::workspace::Workspace::test_new("handoff");
        let disconnected_pane = workspace.test_split(ratatui::layout::Direction::Horizontal);
        let connected_pane = workspace.tabs[0].root_pane;
        state.workspaces = vec![workspace];
        state.ensure_test_terminals();
        let terminal_of = |pane| state.workspaces[0].terminal_id(pane).unwrap().clone();
        let disconnected = terminal_of(disconnected_pane);
        let connected = terminal_of(connected_pane);
        state.terminals.get_mut(&disconnected).unwrap().disconnected =
            Some(crate::terminal::Disconnected {
                exit_code: Some(255),
            });

        let panes = handoff_panes(&state);

        assert_eq!(panes.get(&connected), Some(&connected_pane.raw()));
        assert!(!panes.contains_key(&disconnected));
    }

    #[test]
    fn a_pane_waiting_for_its_container_hands_over_its_pending_history() {
        let mut state = crate::app::AppState::test_new();
        state.workspaces = vec![crate::workspace::Workspace::test_new("handoff")];
        state.ensure_test_terminals();
        let pane = state.workspaces[0].tabs[0].root_pane;
        let terminal_id = state.workspaces[0].terminal_id(pane).unwrap().clone();
        state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .pending_offhost_connect = Some(crate::terminal::PendingOffHostConnect {
            initial_history_ansi: Some("Permission denied\r\n".into()),
            resolving: true,
        });
        let runtimes = crate::terminal::TerminalRuntimeRegistry::new();
        let snapshot =
            crate::persist::capture(&state.workspaces, &state.terminals, &runtimes, None, 0);

        let handed_over = handoff_panes(&state);
        let history = handoff_offhost_history(&snapshot, &state, &runtimes, &handed_over)
            .expect("the pending history");

        assert!(!handed_over.contains_key(&terminal_id));
        assert_eq!(
            history.workspaces[0].tabs[0].panes[&pane.raw()].ansi,
            "Permission denied\r\n"
        );
    }

    #[test]
    fn a_long_disconnected_history_fits_the_per_pane_replay_limit() {
        let mut state = crate::app::AppState::test_new();
        state.workspaces = vec![crate::workspace::Workspace::test_new("handoff")];
        state.ensure_test_terminals();
        let pane = state.workspaces[0].tabs[0].root_pane;
        let terminal_id = state.workspaces[0].terminal_id(pane).unwrap().clone();
        let long = "debug1: a line of verbose ssh output\r\n".repeat(2_000);
        state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .pending_offhost_connect = Some(crate::terminal::PendingOffHostConnect {
            initial_history_ansi: Some(long),
            resolving: true,
        });
        let runtimes = crate::terminal::TerminalRuntimeRegistry::new();
        let snapshot =
            crate::persist::capture(&state.workspaces, &state.terminals, &runtimes, None, 0);

        let history = handoff_offhost_history(&snapshot, &state, &runtimes, &handoff_panes(&state))
            .expect("the tail of the history");

        let kept = &history.workspaces[0].tabs[0].panes[&pane.raw()];
        assert!(kept.ansi.len() <= crate::server::handoff::MAX_REPLAY_BYTES_PER_PANE);
        assert!(kept.ansi.ends_with("output\r\n"));
        assert_eq!(kept.lines, kept.ansi.lines().count());
    }

    #[tokio::test]
    async fn the_handoff_carries_only_the_screens_of_panes_it_cannot_hand_over() {
        let mut state = crate::app::AppState::test_new();
        let mut workspace = crate::workspace::Workspace::test_new("handoff");
        let disconnected_pane = workspace.test_split(ratatui::layout::Direction::Horizontal);
        let connected_pane = workspace.tabs[0].root_pane;
        state.workspaces = vec![workspace];
        state.ensure_test_terminals();
        let terminal_of = |pane| state.workspaces[0].terminal_id(pane).unwrap().clone();
        let disconnected = terminal_of(disconnected_pane);
        let connected = terminal_of(connected_pane);
        state.terminals.get_mut(&disconnected).unwrap().disconnected =
            Some(crate::terminal::Disconnected {
                exit_code: Some(255),
            });
        let mut runtimes = crate::terminal::TerminalRuntimeRegistry::new();
        for (terminal_id, screen) in [
            (&disconnected, &b"Permission denied\r\n"[..]),
            (&connected, &b"LIVE SHELL\r\n"[..]),
        ] {
            runtimes.insert(
                terminal_id.clone(),
                crate::terminal::TerminalRuntime::test_with_scrollback_bytes(40, 5, 4096, screen),
            );
        }
        let snapshot =
            crate::persist::capture(&state.workspaces, &state.terminals, &runtimes, None, 0);

        let history = handoff_offhost_history(&snapshot, &state, &runtimes, &handoff_panes(&state))
            .expect("history of the disconnected pane");

        let panes = &history.workspaces[0].tabs[0].panes;
        assert!(panes[&disconnected_pane.raw()]
            .ansi
            .contains("Permission denied"));
        assert!(!panes.contains_key(&connected_pane.raw()));
    }
}
