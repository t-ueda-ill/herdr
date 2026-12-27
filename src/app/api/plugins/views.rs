//! Plugin views and layouts. A view's command runs only while a client reads
//! the view, at most one run at a time, and the server keeps what it printed
//! last so every client reads the same content.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::super::responses::{encode_error, encode_error_body, encode_success};
use super::board;
use super::manifest::{effective_platforms, ensure_platform_supported};
use super::plugin_manifest_available;
use super::runtime::current_unix_ms;
use crate::api::schema::{
    parse_plugin_view_output, InstalledPluginInfo, PluginCommandLogInfo, PluginCommandStatus,
    PluginLayoutInfo, PluginLayoutReadParams, PluginManifestView, PluginViewContent,
    PluginViewItem, PluginViewKind, PluginViewMenuEntry, PluginViewReadParams,
    PluginViewSelectParams, PluginViewSnapshot, PluginViewState, ResponseResult,
};
use crate::app::App;

/// How long a view counts as read after the last read. Why 30 s: clients
/// read every 2 s, so a client that went away stops the runs soon after.
const VIEW_WATCH_TTL: Duration = Duration::from_secs(30);
/// Why more than other plugin commands: a list of a few hundred items with
/// details passes 64 KiB.
const VIEW_OUTPUT_MAX_BYTES: usize = 1024 * 1024;
/// A run that takes longer is stopped and counts as failed.
const VIEW_RUN_TIMEOUT: Duration = Duration::from_secs(30);
use crate::screen_layout::store::PLUGIN_LAYOUT_MAX_BYTES as LAYOUT_FILE_MAX_BYTES;
/// How many view commands run at once; the rest wait their turn. Why apart
/// from the plugin command limit: views run unasked, and must not take the
/// places of actions the user starts.
const VIEW_RUNS_IN_FLIGHT: usize = 8;

/// What the server keeps of one view, by `<plugin.id>.<view.id>`.
#[derive(Debug, Default)]
pub(crate) struct PluginViewRuntime {
    revision: u64,
    content: Option<PluginViewContent>,
    error: Option<String>,
    refreshed_unix_ms: Option<u64>,
    last_read: Option<Instant>,
    next_run_at: Option<Instant>,
    /// The generation of the run in flight.
    running: Option<u64>,
    /// An event asked for a run.
    due: bool,
    /// The definition the content came from.
    definition: Option<PluginManifestView>,
    /// The run in flight belongs to an older definition: its answer is
    /// dropped, and the next run waits for it so it still counts.
    running_is_stale: bool,
}

impl PluginViewRuntime {
    /// Drops what an older definition printed, so a replaced plugin's view
    /// runs again and a click cannot hand its old items to the new action.
    fn follow(&mut self, view: &PluginManifestView) {
        if self.definition.as_ref() == Some(view) {
            return;
        }
        if self.definition.is_some() {
            self.content = None;
            self.error = None;
            self.running_is_stale = self.running.is_some();
            self.next_run_at = None;
            self.revision += 1;
            self.due = true;
        }
        self.definition = Some(view.clone());
    }

    fn watched(&self, now: Instant) -> bool {
        self.last_read
            .is_some_and(|read| now.saturating_duration_since(read) < VIEW_WATCH_TTL)
    }

    fn state(&self, now: Instant) -> PluginViewState {
        if self.running.is_some() {
            PluginViewState::Running
        } else if !self.watched(now) {
            PluginViewState::Idle
        } else if self.error.is_some() {
            PluginViewState::Failed
        } else if self.content.is_some() {
            PluginViewState::Ready
        } else {
            PluginViewState::Idle
        }
    }

    fn should_run(&self, now: Instant) -> bool {
        self.running.is_none()
            && self.watched(now)
            && (self.due || self.next_run_at.is_some_and(|at| now >= at))
    }

    /// Takes a finished run; returns whether what clients read changed.
    fn finish(
        &mut self,
        result: Result<PluginViewContent, String>,
        interval: Option<Duration>,
        now: Instant,
    ) -> bool {
        self.running = None;
        self.next_run_at = interval.map(|interval| now + interval);
        self.refreshed_unix_ms = Some(current_unix_ms());
        let changed = match result {
            Ok(content) => {
                let changed = self.content.as_ref() != Some(&content) || self.error.is_some();
                self.content = Some(content);
                self.error = None;
                changed
            }
            Err(error) => {
                let changed = self.error.as_ref() != Some(&error);
                self.error = Some(error);
                changed
            }
        };
        if changed {
            self.revision += 1;
        }
        changed
    }
}

/// Splits `<plugin.id>.<id>` at the last dot. Why the last: plugin ids can
/// hold dots and local ids cannot.
fn split_qualified(qualified: &str) -> Option<(&str, &str)> {
    qualified
        .rsplit_once('.')
        .filter(|(plugin, local)| !plugin.is_empty() && !local.is_empty())
}

impl App {
    fn find_plugin_view(
        &self,
        qualified: &str,
    ) -> Result<(InstalledPluginInfo, PluginManifestView), (&'static str, String)> {
        let (plugin_id, view_id) = split_qualified(qualified).ok_or_else(|| {
            (
                "invalid_plugin_view",
                format!("view '{qualified}' is not <plugin.id>.<view.id>"),
            )
        })?;
        let plugin = self
            .state
            .installed_plugins
            .get(plugin_id)
            .filter(|plugin| plugin_manifest_available(plugin))
            .ok_or_else(|| {
                (
                    "plugin_not_found",
                    format!("plugin {plugin_id} is not installed"),
                )
            })?;
        if !plugin.enabled {
            return Err(("plugin_disabled", format!("plugin {plugin_id} is disabled")));
        }
        let view = plugin
            .views
            .iter()
            .find(|view| view.id == view_id)
            .ok_or_else(|| {
                (
                    "plugin_view_not_found",
                    format!("view {qualified} not found"),
                )
            })?;
        Ok((plugin.clone(), view.clone()))
    }

    fn plugin_view_snapshot(
        &self,
        qualified: &str,
        plugin: &InstalledPluginInfo,
        view: &PluginManifestView,
        since_revision: Option<u64>,
        now: Instant,
    ) -> PluginViewSnapshot {
        let runtime = self.plugin_views.get(qualified);
        let revision = runtime.map_or(0, |runtime| runtime.revision);
        PluginViewSnapshot {
            view: qualified.to_string(),
            title: view.title.clone(),
            kind: view.kind,
            revision,
            state: runtime.map_or(PluginViewState::Idle, |runtime| runtime.state(now)),
            content: runtime
                .filter(|_| since_revision != Some(revision))
                .and_then(|runtime| runtime.content.clone()),
            error: runtime.and_then(|runtime| runtime.error.clone()),
            refreshed_unix_ms: runtime.and_then(|runtime| runtime.refreshed_unix_ms),
            selectable: view.on_select.is_some(),
            menu: view
                .menu
                .iter()
                .map(|action| PluginViewMenuEntry {
                    action: action.clone(),
                    title: plugin
                        .actions
                        .iter()
                        .find(|known| &known.id == action)
                        .map_or_else(|| action.clone(), |known| known.title.clone()),
                })
                .collect(),
            movable: view.on_move.is_some(),
        }
    }

    fn pane_of_card(&self, item_id: &str) -> Option<String> {
        match board::card(item_id) {
            board::Card::Pane(pane) => Some(pane.to_string()),
            board::Card::Task(task) => self.task_pane(task),
        }
    }

    /// Whether `params` chooses a card of the agent board, which focuses an
    /// agent as `agent.focus` does.
    pub(crate) fn focuses_from_board(params: &PluginViewSelectParams) -> bool {
        params.view == board::BOARD_VIEW && params.move_to.is_none()
    }

    /// The agent target such a choice focuses.
    pub(crate) fn board_focus_target(&self, params: &PluginViewSelectParams) -> Option<String> {
        Self::focuses_from_board(params)
            .then(|| self.pane_of_card(&params.item_id))
            .flatten()
    }

    /// Makes the agent board from the server's state for this read.
    fn read_board(&mut self, id: String, since_revision: Option<u64>) -> String {
        let now = Instant::now();
        let now_ms = current_unix_ms();
        let agents = self.collect_agent_infos();
        // Why not what herdr sent about assumptions: its agent keeps the
        // card, which carries the mark that asks and shows the answer.
        let tasks: Vec<&crate::tasks::Task> = self
            .state
            .tasks
            .iter()
            .filter(|task| task.purpose.is_none())
            .collect();
        let spaces = self
            .state
            .workspaces
            .iter()
            .enumerate()
            .map(|(index, _)| self.workspace_info(index))
            .map(|info| (info.workspace_id, info.label))
            .collect();
        let standings = self
            .pane_standings()
            .into_iter()
            .map(|standing| (standing.pane_id.clone(), standing))
            .collect();
        let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"));
        let content = board::board(&board::BoardFacts {
            agents: &agents,
            tasks: &tasks,
            spaces: &spaces,
            standings: &standings,
            home: home.as_deref().ok(),
            now_ms,
        });
        let runtime = self
            .plugin_views
            .entry(board::BOARD_VIEW.into())
            .or_default();
        // Why not marked as read: a read view runs its command on events,
        // and a plugin `herdr` with a view `board` would overwrite this one.
        // Why no interval: it costs a read and no command, so nothing has
        // to run between the reads.
        runtime.finish(Ok(content), None, now);
        let view = PluginViewSnapshot {
            view: board::BOARD_VIEW.into(),
            title: board::BOARD_TITLE.into(),
            kind: PluginViewKind::Board,
            revision: runtime.revision,
            state: PluginViewState::Ready,
            content: runtime
                .content
                .clone()
                .filter(|_| since_revision != Some(runtime.revision)),
            error: None,
            refreshed_unix_ms: runtime.refreshed_unix_ms,
            selectable: true,
            menu: Vec::new(),
            movable: true,
        };
        encode_success(id, ResponseResult::PluginView { view })
    }

    /// A click focuses the card's agent. Only a task dropped on Stalled
    /// does something: a task herdr has not sent is cancelled, and one sent
    /// since the read is refused as `task.cancel` refuses it. Every other
    /// drop is left to the next read, which puts the card where its state
    /// says.
    fn choose_on_board(&mut self, id: String, params: &PluginViewSelectParams) -> String {
        let action = if let Some(to) = &params.move_to {
            if let (board::Card::Task(task), Some(board::STALLED)) =
                (board::card(&params.item_id), to.parent_id.as_deref())
            {
                // Why quiet for the rest: a card already stalled or done
                // lands here when dropped in its own column.
                if let Err(
                    err @ crate::tasks::CancelError::AlreadySent(
                        crate::api::schema::TaskState::Submitted
                        | crate::api::schema::TaskState::Running
                        | crate::api::schema::TaskState::NeedsInput,
                    ),
                ) = self.cancel_queued_task(task)
                {
                    return Self::cancel_refused(id, task, err);
                }
            }
            "move"
        } else {
            // Why quiet with none: a finished task outlives its pane.
            if let Some(pane) = self.pane_of_card(&params.item_id) {
                if let Err(err) = self.focus_agent_target(&pane) {
                    return encode_error_body(id, self.agent_target_error_body(err));
                }
            }
            "focus"
        };
        let log = board::chosen(action, current_unix_ms());
        encode_success(id, ResponseResult::PluginViewSelected { log })
    }

    pub(in crate::app::api) fn handle_plugin_view_read(
        &mut self,
        id: String,
        params: PluginViewReadParams,
    ) -> String {
        if params.view == board::BOARD_VIEW {
            return self.read_board(id, params.since_revision);
        }
        // Why only when unknown: clients read every two seconds, and the
        // registry is a file.
        if self.find_plugin_view(&params.view).is_err() {
            if let Err(err) = self.refresh_installed_plugins() {
                return encode_error(id, "plugin_registry_load_failed", err.to_string());
            }
        }
        let (plugin, view) = match self.find_plugin_view(&params.view) {
            Ok(found) => found,
            Err((code, message)) => return encode_error(id, code, message),
        };
        if let Err((code, message)) = ensure_platform_supported(
            effective_platforms(&view.platforms, &plugin.platforms),
            &format!("view '{}'", params.view),
        ) {
            return encode_error(id, code, message);
        }
        let now = Instant::now();
        let runtime = self.plugin_views.entry(params.view.clone()).or_default();
        runtime.follow(&view);
        // Why run on the first read of a spell: what showed before may be
        // stale by now.
        if !runtime.watched(now) {
            runtime.due = true;
        }
        runtime.last_read = Some(now);
        self.handle_plugin_view_tasks(now);
        let snapshot =
            self.plugin_view_snapshot(&params.view, &plugin, &view, params.since_revision, now);
        encode_success(id, ResponseResult::PluginView { view: snapshot })
    }

    pub(in crate::app::api) fn handle_plugin_view_select(
        &mut self,
        id: String,
        params: PluginViewSelectParams,
    ) -> String {
        let declared = if params.view == board::BOARD_VIEW {
            None
        } else {
            match self.find_plugin_view(&params.view) {
                Ok(found) => Some(found),
                Err((code, message)) => return encode_error(id, code, message),
            }
        };
        let item = self
            .plugin_views
            .get(&params.view)
            .and_then(|runtime| runtime.content.as_ref())
            .and_then(|content| content.choice(&params.item_id));
        let current = self
            .plugin_views
            .get(&params.view)
            .map_or(0, |runtime| runtime.revision);
        // Why refused: an item id can name another row after a refresh,
        // and the action must get the row the user saw.
        if params.revision.is_some_and(|seen| seen != current) {
            return encode_error(
                id,
                "plugin_view_changed",
                format!("view {} changed; choose again", params.view),
            );
        }
        let Some(item) = item else {
            return encode_error(
                id,
                "plugin_view_item_not_found",
                format!("view {} has no item {}", params.view, params.item_id),
            );
        };
        let Some((plugin, view)) = declared else {
            return self.choose_on_board(id, &params);
        };
        let action_id = match choose_view_action(&view, &item, &params) {
            Ok(action) => action,
            Err((code, message)) => {
                return encode_error(id, code, format!("view {}: {message}", params.view))
            }
        };
        let move_json = match params
            .move_to
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
        {
            Ok(json) => json,
            Err(err) => return encode_error(id, "invalid_plugin_view_move", err.to_string()),
        };
        let (plugin, action) = match self.find_plugin_action(Some(&plugin.plugin_id), &action_id) {
            Ok(found) => found,
            Err((code, message)) => return encode_error(id, code, message),
        };
        if let Err((code, message)) = ensure_platform_supported(
            effective_platforms(&action.platforms, &plugin.platforms),
            &format!("action '{}'", action.qualified_id()),
        ) {
            return encode_error(id, code, message);
        }
        let item_json = match serde_json::to_string(&item) {
            Ok(json) => json,
            Err(err) => return encode_error(id, "invalid_plugin_view_item", err.to_string()),
        };
        let context = self.current_plugin_context(&id);
        match self.start_plugin_command(
            &plugin,
            Some(action.action_id.clone()),
            None,
            action.command.clone(),
            &context,
            None,
            [
                ("HERDR_PLUGIN_VIEW_ID".to_string(), params.view.clone()),
                ("HERDR_PLUGIN_VIEW_ITEM_JSON".to_string(), item_json),
            ]
            .into_iter()
            .chain(move_json.map(|json| ("HERDR_PLUGIN_VIEW_MOVE_JSON".to_string(), json)))
            .collect(),
        ) {
            Ok(log) => encode_success(id, ResponseResult::PluginViewSelected { log }),
            Err((code, message)) => encode_error(id, code, message),
        }
    }

    pub(in crate::app::api) fn handle_plugin_layout_list(&mut self, id: String) -> String {
        if let Err(err) = self.refresh_installed_plugins() {
            return encode_error(id, "plugin_registry_load_failed", err.to_string());
        }
        let layouts = self
            .state
            .installed_plugins
            .values()
            .filter(|plugin| plugin.enabled && plugin_manifest_available(plugin))
            .flat_map(|plugin| {
                plugin.layouts.iter().map(|layout| PluginLayoutInfo {
                    layout: format!("{}.{}", plugin.plugin_id, layout.id),
                    plugin_id: plugin.plugin_id.clone(),
                    title: layout.title.clone(),
                })
            })
            .collect();
        encode_success(id, ResponseResult::PluginLayoutList { layouts })
    }

    pub(in crate::app::api) fn handle_plugin_layout_read(
        &mut self,
        id: String,
        params: PluginLayoutReadParams,
    ) -> String {
        if let Err(err) = self.refresh_installed_plugins() {
            return encode_error(id, "plugin_registry_load_failed", err.to_string());
        }
        match self.read_plugin_layout(&params.layout) {
            Ok((layout, text)) => encode_success(id, ResponseResult::PluginLayout { layout, text }),
            Err((code, message)) => encode_error(id, code, message),
        }
    }

    fn read_plugin_layout(
        &self,
        qualified: &str,
    ) -> Result<(PluginLayoutInfo, String), (&'static str, String)> {
        let not_found = || {
            (
                "plugin_layout_not_found",
                format!("layout {qualified} not found"),
            )
        };
        let (plugin_id, layout_id) = split_qualified(qualified).ok_or_else(not_found)?;
        let plugin = self
            .state
            .installed_plugins
            .get(plugin_id)
            .filter(|plugin| plugin.enabled && plugin_manifest_available(plugin))
            .ok_or_else(not_found)?;
        let layout = plugin
            .layouts
            .iter()
            .find(|layout| layout.id == layout_id)
            .ok_or_else(not_found)?;
        // Why check again here: the folder can change after it was linked.
        let root = std::path::Path::new(&plugin.manifest_path)
            .parent()
            .and_then(|root| root.canonicalize().ok())
            .ok_or_else(not_found)?;
        let file = root
            .join(&layout.file)
            .canonicalize()
            .ok()
            .filter(|file| file.starts_with(&root))
            .ok_or_else(|| {
                (
                    "plugin_layout_unreadable",
                    format!("layout {qualified} file is not inside the plugin folder"),
                )
            })?;
        let too_large =
            std::fs::metadata(&file).is_ok_and(|meta| meta.len() > LAYOUT_FILE_MAX_BYTES);
        if too_large {
            return Err((
                "plugin_layout_unreadable",
                format!("layout {qualified} is larger than {LAYOUT_FILE_MAX_BYTES} bytes"),
            ));
        }
        let text = std::fs::read_to_string(&file)
            .map_err(|err| ("plugin_layout_unreadable", err.to_string()))?;
        Ok((
            PluginLayoutInfo {
                layout: qualified.to_string(),
                plugin_id: plugin.plugin_id.clone(),
                title: layout.title.clone(),
            },
            text,
        ))
    }

    /// Starts the runs that are due for views being read.
    pub(crate) fn handle_plugin_view_tasks(&mut self, now: Instant) {
        let running = self
            .plugin_views
            .values()
            .filter(|runtime| runtime.running.is_some())
            .count();
        let due: Vec<String> = self
            .plugin_views
            .iter()
            .filter(|(_, runtime)| runtime.should_run(now))
            .map(|(key, _)| key.clone())
            .take(VIEW_RUNS_IN_FLIGHT.saturating_sub(running))
            .collect();
        for key in due {
            self.start_plugin_view_run(&key, now);
        }
    }

    pub(crate) fn next_plugin_view_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        // Why none while every place is taken: a due view could not start,
        // and its past deadline would wake the loop at once, over and over.
        // A finishing run's event wakes it instead.
        let running = self
            .plugin_views
            .values()
            .filter(|runtime| runtime.running.is_some())
            .count();
        if running >= VIEW_RUNS_IN_FLIGHT {
            return None;
        }
        self.plugin_views
            .values()
            .filter(|runtime| runtime.running.is_none() && runtime.watched(now))
            .filter_map(|runtime| runtime.next_run_at)
            .min()
    }

    /// Asks for a run of the views read now that name `event`.
    pub(crate) fn mark_plugin_views_due(&mut self, event: &str) {
        let now = Instant::now();
        let plugins = &self.state.installed_plugins;
        for (key, runtime) in &mut self.plugin_views {
            if !runtime.watched(now) {
                continue;
            }
            let names_event = split_qualified(key)
                .and_then(|(plugin_id, view_id)| {
                    plugins
                        .get(plugin_id)?
                        .views
                        .iter()
                        .find(|view| view.id == view_id)
                })
                .is_some_and(|view| view.events.iter().any(|name| name == event));
            if names_event {
                runtime.due = true;
            }
        }
    }

    fn start_plugin_view_run(&mut self, key: &str, now: Instant) {
        let found = self.find_plugin_view(key);
        let generation = self.next_plugin_view_generation;
        self.next_plugin_view_generation += 1;
        let Some(runtime) = self.plugin_views.get_mut(key) else {
            return;
        };
        runtime.due = false;
        // Why checked again: the manifest can change between reads.
        let found = found.and_then(|(plugin, view)| {
            ensure_platform_supported(
                effective_platforms(&view.platforms, &plugin.platforms),
                &format!("view '{key}'"),
            )
            .map(|()| (plugin, view))
        });
        let (plugin, view) = match found {
            Ok(found) => found,
            Err((_, message)) => {
                runtime.finish(Err(message), None, now);
                return;
            }
        };
        runtime.running = Some(generation);
        let context = self.current_plugin_context(&format!("view:{key}"));
        let env = self
            .plugin_command_env(&plugin, None, None, &context, None)
            .map(|mut env| {
                env.push(("HERDR_PLUGIN_VIEW_ID".to_string(), key.to_string()));
                env
            });
        let env = match env {
            Ok(env) => env,
            Err((_, message)) => {
                self.finish_plugin_view_run(key.to_string(), generation, Err(message));
                return;
            }
        };
        let root = std::path::PathBuf::from(&plugin.plugin_root);
        let event_tx = self.event_tx.clone();
        let key_owned = key.to_string();
        let command = view.command.clone();
        tokio::spawn(async move {
            let result = run_view_command(&command, &root, env, VIEW_RUN_TIMEOUT).await;
            let _ = event_tx
                .send(crate::events::AppEvent::PluginViewFinished {
                    view: key_owned,
                    generation,
                    result,
                })
                .await;
        });
    }

    pub(crate) fn finish_plugin_view_run(
        &mut self,
        key: String,
        generation: u64,
        result: Result<String, String>,
    ) {
        let interval = self
            .find_plugin_view(&key)
            .ok()
            .and_then(|(_, view)| view.interval_seconds)
            .map(Duration::from_secs);
        let Some(runtime) = self.plugin_views.get_mut(&key) else {
            return;
        };
        if runtime.running != Some(generation) {
            return;
        }
        if runtime.running_is_stale {
            runtime.running = None;
            runtime.running_is_stale = false;
            return;
        }
        let parsed = result.and_then(|stdout| parse_plugin_view_output(&stdout));
        if let Err(error) = &parsed {
            // Why log failures only: a view runs every few seconds, and
            // successful runs would push every other log out.
            let (plugin_id, _) = split_qualified(&key).unwrap_or((key.as_str(), ""));
            let finished = current_unix_ms();
            let log = PluginCommandLogInfo {
                log_id: format!("plugin-log-{}", self.state.next_plugin_command_log_id),
                plugin_id: plugin_id.to_string(),
                action_id: None,
                event: None,
                command: Vec::new(),
                status: PluginCommandStatus::Failed,
                started_unix_ms: finished,
                finished_unix_ms: Some(finished),
                exit_code: None,
                stdout: None,
                stderr: None,
                error: Some(format!("view {key}: {error}")),
            };
            self.state.next_plugin_command_log_id += 1;
            self.push_plugin_command_log(log);
        }
        if let Some(runtime) = self.plugin_views.get_mut(&key) {
            runtime.finish(parsed, interval, Instant::now());
        }
    }
}

/// Runs a view command to its end or the timeout; its stdout, or why not.
/// Why in its own process group: a process the command started keeps the
/// output open after the command ends, and would leak on every interval.
async fn run_view_command(
    command: &[String],
    root: &std::path::Path,
    env: Vec<(String, String)>,
    timeout: Duration,
) -> Result<String, String> {
    use tokio::io::AsyncReadExt as _;

    let (program, args) = command
        .split_first()
        .ok_or_else(|| "the view command is empty".to_string())?;
    let mut process = crate::plugin_command::command_for_argv_in_dir(program, args, root);
    process
        .envs(env)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    crate::platform::configure_status_command(&mut process);
    let mut process = tokio::process::Command::from(process);
    process.kill_on_drop(true);
    let mut child = process
        .spawn()
        .map_err(|err| format!("could not start the view command: {err}"))?;
    let mut group = crate::platform::StatusCommandGuard::new(&child)
        .map_err(|err| format!("could not start the view command: {err}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    // Reads to the end, keeping `cap` bytes; draining the rest lets the
    // command finish instead of blocking on a full pipe.
    async fn read_capped(
        reader: Option<impl tokio::io::AsyncRead + Unpin>,
        cap: usize,
    ) -> (Vec<u8>, bool) {
        let Some(mut reader) = reader else {
            return (Vec::new(), false);
        };
        let mut kept = Vec::new();
        let mut buf = [0u8; 8192];
        let mut over = false;
        loop {
            match reader.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = cap.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                    over |= n > room;
                }
            }
        }
        (kept, over)
    }
    let run = async {
        let wait = async {
            let status = child.wait().await;
            // Ends what the command left running, which closes the pipes.
            group.terminate();
            status
        };
        tokio::join!(
            wait,
            read_capped(stdout, VIEW_OUTPUT_MAX_BYTES),
            read_capped(stderr, 64 * 1024)
        )
    };
    let (status, (stdout, over), (stderr, _)) = tokio::time::timeout(timeout, run)
        .await
        .map_err(|_| format!("the view command ran longer than {} s", timeout.as_secs()))?;
    let status = status.map_err(|err| err.to_string())?;
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr);
        let tail: String = stderr
            .trim()
            .chars()
            .rev()
            .take(300)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return Err(match status.code() {
            Some(code) if tail.is_empty() => format!("the view command exited with {code}"),
            Some(code) => format!("the view command exited with {code}: {tail}"),
            None => "the view command was stopped by a signal".to_string(),
        });
    }
    if over {
        return Err(format!(
            "the view output is larger than {VIEW_OUTPUT_MAX_BYTES} bytes"
        ));
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

pub(crate) type PluginViews = HashMap<String, PluginViewRuntime>;

/// The action a choice runs. Why each must be declared in the manifest: the
/// item and the request come from a view command's output and a client, and
/// neither may run an action the plugin did not offer for this view.
fn choose_view_action(
    view: &PluginManifestView,
    item: &PluginViewItem,
    params: &PluginViewSelectParams,
) -> Result<String, (&'static str, String)> {
    if params.move_to.is_some() {
        return view.on_move.clone().ok_or((
            "plugin_view_not_movable",
            "has no on_move action".to_string(),
        ));
    }
    let offered =
        |action: &String| view.on_select.as_ref() == Some(action) || view.menu.contains(action);
    if let Some(action) = &params.action {
        return if view.menu.contains(action) {
            Ok(action.clone())
        } else {
            Err((
                "plugin_view_action_not_offered",
                format!("action {action} is not in its menu"),
            ))
        };
    }
    if let Some(action) = &item.action {
        return if offered(action) {
            Ok(action.clone())
        } else {
            Err((
                "plugin_view_action_not_offered",
                format!("item action {action} is neither on_select nor in its menu"),
            ))
        };
    }
    view.on_select.clone().ok_or((
        "plugin_view_not_selectable",
        "has no on_select action".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(label: &str) -> PluginViewContent {
        PluginViewContent::List {
            items: vec![PluginViewItem {
                id: "a".into(),
                label: label.into(),
                ..PluginViewItem::default()
            }],
        }
    }

    #[test]
    fn a_view_runs_only_while_it_is_read() {
        let now = Instant::now();
        let mut runtime = PluginViewRuntime {
            due: true,
            ..Default::default()
        };
        assert!(!runtime.should_run(now), "never read");
        runtime.last_read = Some(now);
        assert!(runtime.should_run(now));
        assert!(
            !runtime.should_run(now + VIEW_WATCH_TTL),
            "nobody read it for the watch time"
        );
    }

    #[test]
    fn one_run_at_a_time() {
        let now = Instant::now();
        let runtime = PluginViewRuntime {
            due: true,
            last_read: Some(now),
            running: Some(1),
            ..Default::default()
        };
        assert!(!runtime.should_run(now));
        assert_eq!(runtime.state(now), PluginViewState::Running);
    }

    #[test]
    fn the_revision_moves_only_when_what_clients_read_changes() {
        let now = Instant::now();
        let mut runtime = PluginViewRuntime {
            last_read: Some(now),
            running: Some(1),
            ..Default::default()
        };
        assert!(runtime.finish(Ok(list("x")), None, now));
        assert_eq!(runtime.revision, 1);
        runtime.running = Some(2);
        assert!(!runtime.finish(Ok(list("x")), None, now), "same content");
        assert_eq!(runtime.revision, 1);
        runtime.running = Some(3);
        assert!(runtime.finish(Err("boom".into()), None, now));
        assert_eq!(runtime.state(now), PluginViewState::Failed);
        assert_eq!(runtime.content, Some(list("x")), "the last content stays");
        runtime.running = Some(4);
        assert!(runtime.finish(Ok(list("x")), None, now), "the error went");
        assert_eq!(runtime.state(now), PluginViewState::Ready);
    }

    #[test]
    fn the_interval_schedules_the_next_run() {
        let now = Instant::now();
        let mut runtime = PluginViewRuntime {
            last_read: Some(now),
            running: Some(1),
            ..Default::default()
        };
        runtime.finish(Ok(list("x")), Some(Duration::from_secs(10)), now);
        assert!(!runtime.should_run(now + Duration::from_secs(9)));
        runtime.last_read = Some(now + Duration::from_secs(9));
        assert!(runtime.should_run(now + Duration::from_secs(10)));
    }

    fn definition(command: &str) -> PluginManifestView {
        PluginManifestView {
            id: "v".into(),
            title: "V".into(),
            kind: Default::default(),
            platforms: None,
            command: vec![command.into()],
            interval_seconds: None,
            events: Vec::new(),
            on_select: None,
            menu: Vec::new(),
            on_move: None,
        }
    }

    #[test]
    fn a_changed_definition_drops_the_old_content_and_runs_again() {
        let now = Instant::now();
        let mut runtime = PluginViewRuntime {
            last_read: Some(now),
            ..Default::default()
        };
        runtime.follow(&definition("old"));
        runtime.running = Some(1);
        runtime.finish(Ok(list("x")), None, now);
        runtime.follow(&definition("old"));
        assert_eq!(runtime.content, Some(list("x")), "same definition");
        runtime.running = Some(2);
        runtime.follow(&definition("new"));
        assert_eq!(runtime.content, None);
        assert_eq!(runtime.revision, 2);
        assert!(
            !runtime.should_run(now),
            "the old run still holds its place"
        );
        assert!(runtime.running_is_stale);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_process_left_holding_the_output_is_ended_with_the_run() {
        let started = Instant::now();
        let result = run_view_command(
            &["sh".into(), "-c".into(), "sleep 20 & printf done".into()],
            &std::env::temp_dir(),
            Vec::new(),
            Duration::from_secs(10),
        )
        .await;
        assert_eq!(result, Ok("done".to_string()));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_run_past_the_timeout_fails() {
        let result = run_view_command(
            &["sh".into(), "-c".into(), "sleep 20".into()],
            &std::env::temp_dir(),
            Vec::new(),
            Duration::from_millis(300),
        )
        .await;
        assert!(result.is_err_and(|err| err.contains("ran longer")));
    }

    #[test]
    fn qualified_names_split_at_the_last_dot() {
        assert_eq!(
            split_qualified("example.prs.list"),
            Some(("example.prs", "list"))
        );
        assert_eq!(split_qualified("nodot"), None);
        assert_eq!(split_qualified(".x"), None);
    }
}
