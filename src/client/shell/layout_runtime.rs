//! Keeps the chosen screen layout current: rereads the layout files, asks
//! the active server for its plugin layouts and for the plugin views the
//! layout shows, and runs the layout's commands.

use std::time::{Duration, Instant};

use crate::api::schema::{
    EmptyParams, Method, PluginLayoutInfo, PluginLayoutReadParams, PluginViewSnapshot,
    ResponseResult,
};
use crate::screen_layout::model::{BuiltinView, Client, Command, Layout, Token, ViewRef};
use crate::screen_layout::store::DEFAULT_NAME;

use super::endpoint_queries::EndpointQueryKind;
use super::shell_layout::ShellScreenLayout;
use super::*;

/// How often the layout files are looked at again. Why not a watcher: the
/// folder is small, and the shell already wakes every 100 ms.
const FILES_INTERVAL: Duration = Duration::from_secs(2);
/// How long a shown plugin view waits after its answer before it is asked
/// again, as the window does.
const VIEW_INTERVAL: Duration = Duration::from_secs(2);

/// The plugin side of layouts for the active server.
#[derive(Debug, Default)]
pub(super) struct LayoutPlugins {
    pub(super) cache: crate::screen_layout::plugin_cache::PluginCache,
    /// The server and boot the cache belongs to.
    pub(super) owner: Option<(ClientEndpointId, String)>,
    /// When each view's last answer came.
    answered_at: HashMap<String, Instant>,
    /// Plugin layouts listed and not read yet.
    pub(super) to_read: Vec<String>,
    /// A layout applied from an answer moved the terminals.
    resize_pending: bool,
    /// The layout list was opened, so the layouts are wanted even while
    /// the shell's own arrangement is drawn.
    pub(super) wanted: bool,
    /// The server answered the layout list at least once.
    listed: bool,
}

impl LayoutPlugins {
    /// Asks for `view` on the next tick rather than after the interval.
    pub(super) fn ask_again(&mut self, view: &str) {
        self.answered_at.remove(view);
    }

    /// Whether a shown picture turns to another text frame between `from`
    /// and `to` milliseconds.
    pub(super) fn frame_turns(&self, views: &[String], from: u128, to: u128) -> bool {
        views.iter().any(|name| {
            let Some(crate::api::schema::PluginViewContent::Image {
                frames, frame_ms, ..
            }) = self.cache.view(name).and_then(|view| view.content.as_ref())
            else {
                return false;
            };
            let count = frames.iter().filter(|frame| frame.text.is_some()).count();
            super::layout_views::frame_index(count, *frame_ms, from)
                != super::layout_views::frame_index(count, *frame_ms, to)
        })
    }
}

impl ClientShellState {
    /// The layout to draw: one a command picked, kept across attaches, else
    /// `[ui] layout`, else the shell's own.
    pub(super) fn chosen_layout_name(&self) -> &str {
        self.layout_override
            .as_deref()
            .or(self.config.layout.as_deref())
            .unwrap_or(DEFAULT_NAME)
    }

    /// Runs the periodic layout work. Returns whether the screen changed.
    pub(crate) fn tick_layouts(&mut self, now: Instant, outcome: &mut ClientShellInput) {
        // Why nothing without a chosen layout: the shell's own arrangement
        // needs no files and no plugin queries until the list asks.
        if self.chosen_layout_name() == DEFAULT_NAME && !self.layout_plugins.wanted {
            return;
        }
        let due = self
            .layouts_scanned_at
            .is_none_or(|at| now.saturating_duration_since(at) >= FILES_INTERVAL);
        if due {
            self.layouts_scanned_at = Some(now);
            let dir = crate::config::config_dir().join("layouts");
            let changed = self.layout_store.scan(&dir);
            // Why only on a change: a broken or missing layout would
            // otherwise say so again every scan.
            if !changed.is_empty() {
                self.refresh_layout_list();
                outcome.repaint |= self.layouts_listed();
            }
            if changed.iter().any(|name| name == self.chosen_layout_name()) {
                self.apply_layout(outcome);
            }
        }
        self.poll_layout_plugins(now, outcome);
        let to = now.saturating_duration_since(self.layout_clock).as_millis();
        let from = std::mem::replace(&mut self.layout_frame_clock, to);
        if self
            .layout_plugins
            .frame_turns(&self.shown_plugin_views(), from, to)
        {
            outcome.repaint = true;
        }
    }

    /// Draws the chosen layout, or the shell's own when it is the default,
    /// missing or broken.
    pub(super) fn apply_layout(&mut self, outcome: &mut ClientShellInput) {
        // Why the size before the edit ends: an edit takes a row from the
        // panes, which they get back when it ends here.
        let surface_before = self
            .last_composed_size
            .map(|(cols, rows)| self.layout(cols, rows).pane_surface);
        self.keep_layout_edit_on_shown();
        let name = self.chosen_layout_name().to_string();
        let next = match self.layout_store.get(&name) {
            Some(Ok(layout)) => Some(layout.clone()),
            Some(Err(error)) => {
                let error = error.clone();
                outcome.repaint |= self.push_endpoint_notice(
                    ClientEndpointNoticeKind::Rejected,
                    format!("layout:{name}"),
                    "Layout not drawn",
                    format!("{name}: {error}"),
                );
                None
            }
            // Why only once the plugins answered: a plugin's layout is
            // missing until then.
            None if name != DEFAULT_NAME
                && self.layout_plugins.listed
                && self.layout_plugins.to_read.is_empty() =>
            {
                outcome.repaint |= self.push_endpoint_notice(
                    ClientEndpointNoticeKind::Rejected,
                    format!("layout:{name}"),
                    "Layout not drawn",
                    format!(
                        "{name}: no {} and no plugin layout of that name",
                        crate::config::config_dir()
                            .join("layouts")
                            .join(format!("{name}.toml"))
                            .display()
                    ),
                );
                None
            }
            None => None,
        };
        let same = match (&self.screen_layout, &next) {
            (Some(shown), Some(layout)) => shown.name == name && *shown.layout == *layout,
            (None, None) => true,
            _ => false,
        };
        if same {
            // Why still look: an edit that ended above gave its row back.
            let surface_after = self
                .last_composed_size
                .map(|(cols, rows)| self.layout(cols, rows).pane_surface);
            if surface_before != surface_after {
                self.invalidate_pane_surface();
                outcome.resize = true;
            }
            return;
        }
        if let Some(layout) = &next {
            let skipped = skipped_parts(layout);
            if !skipped.is_empty() {
                outcome.repaint |= self.push_endpoint_notice(
                    ClientEndpointNoticeKind::Unsupported,
                    format!("layout-skipped:{name}"),
                    "Layout drawn without",
                    skipped.join(", "),
                );
            }
        }
        self.layout_overlay = None;
        self.screen_layout = next.map(|layout| {
            let mut shown = ShellScreenLayout::new(name, layout);
            if let Some(sizes) = self.layout_sizes.get(&shown.name) {
                shown.choices.restore_dragged(sizes);
            }
            shown
        });
        self.bind_layout_keys(outcome);
        self.apply_layout_colors();
        outcome.repaint = true;
        let surface_after = self
            .last_composed_size
            .map(|(cols, rows)| self.layout(cols, rows).pane_surface);
        if surface_before != surface_after {
            self.invalidate_pane_surface();
            outcome.resize = true;
        }
    }

    /// Reads the layout's keys against the shell's `[keys]`, and says which
    /// stay the shell's.
    pub(super) fn bind_layout_keys(&mut self, outcome: &mut ClientShellInput) {
        let Some(shown) = self.screen_layout.as_mut() else {
            return;
        };
        shown.keys = super::layout_keys::LayoutKeys::new(
            &shown.layout,
            &self.config.keybinds.keybinds,
            &self.config.keybinds.prefix,
        );
        if shown.keys.taken.is_empty() {
            return;
        }
        let taken = shown.keys.taken.join(", ");
        let name = shown.name.clone();
        outcome.repaint |= self.push_endpoint_notice(
            ClientEndpointNoticeKind::Unsupported,
            format!("layout-keys:{name}"),
            "Layout keys kept by [keys]",
            taken,
        );
    }

    /// Puts the layout's colours over the theme's, or takes them away.
    pub(super) fn apply_layout_colors(&mut self) {
        if let Some(base) = self.layout_base_palette.take() {
            self.config.palette = base;
        }
        let Some(colors) = self
            .screen_layout
            .as_ref()
            .map(|shown| shown.layout.colors.clone())
            .filter(|colors| !colors.is_empty())
        else {
            return;
        };
        self.layout_base_palette = Some(self.config.palette.clone());
        for (token, rgb) in colors {
            let color = ratatui::style::Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
            let palette = &mut self.config.palette;
            match token {
                // Why the terminal's own: the shell leaves the background
                // to the terminal, so a layout cannot repaint it.
                Token::Bg => {}
                Token::Rail => palette.sidebar_bg = color,
                Token::Panel => palette.panel_bg = color,
                Token::Border => palette.surface_dim = color,
                Token::Text => palette.text = color,
                Token::Muted => palette.overlay0 = color,
                Token::Accent => palette.accent = color,
                Token::Selected => palette.active_row_bg = color,
                Token::Hover => palette.surface1 = color,
            }
        }
    }

    pub(super) fn layout_direct_key(&self, key: &crate::input::TerminalKey) -> Option<Command> {
        if self.layout_compact() {
            return None;
        }
        self.screen_layout.as_ref()?.keys.direct(key).cloned()
    }

    pub(super) fn layout_prefixed_key(&self, key: &crate::input::TerminalKey) -> Option<Command> {
        if self.layout_compact() {
            return None;
        }
        self.screen_layout.as_ref()?.keys.prefixed(key).cloned()
    }

    /// The window is narrow enough for the compact arrangement, which draws
    /// no layout, so the layout's keys and overlays rest.
    pub(super) fn layout_compact(&self) -> bool {
        self.last_composed_size
            .is_some_and(|(cols, _)| cols <= self.config.mobile_width_threshold)
    }

    /// Lets go of one server's plugin answers and what the user held in
    /// them, as the client moves to another server. Why before the next
    /// poll: a frame of the new server can be drawn, and pressed, first.
    pub(super) fn forget_layout_plugins(&mut self) {
        self.layout_plugins = LayoutPlugins {
            wanted: self.layout_plugins.wanted,
            ..LayoutPlugins::default()
        };
        self.layout_view_uis.clear();
        self.layout_view_hits.clear();
        if matches!(
            self.layout_menu.as_ref().map(|menu| &menu.offers),
            Some(super::layout_mouse::LayoutMenuFor::Item { .. })
        ) {
            self.layout_menu = None;
        }
        if matches!(self.chrome_drag, Some(ClientChromeDrag::LayoutItem { .. })) {
            self.chrome_drag = None;
        }
    }

    /// Opens the list of layouts at `at`: each to draw, the shown one
    /// marked, then a copy of the shown one to edit.
    pub(super) fn open_layout_list(&mut self, at: (u16, u16)) {
        if !self.layout_plugins.wanted {
            // Why the next tick reads the files: it applies a change to the
            // chosen layout too, and then lists them again.
            self.layout_plugins.wanted = true;
            self.layouts_scanned_at = None;
        }
        let shown = self.chosen_layout_name().to_string();
        let choices = self.layout_store.choices();
        let mut labels: Vec<String> = choices
            .iter()
            .map(|choice| {
                let mark = if choice.name == shown { "● " } else { "  " };
                format!("{mark}{}", choice.title)
            })
            .collect();
        labels.push("  copy to edit".to_string());
        labels.push("  edit on screen".to_string());
        self.layout_menu = Some(super::layout_mouse::LayoutMenu {
            offers: super::layout_mouse::LayoutMenuFor::Layouts {
                names: choices.into_iter().map(|choice| choice.name).collect(),
                labels,
            },
            x: at.0,
            y: at.1,
            highlighted: Some(0),
            scroll: 0,
            rows: Vec::new(),
        });
    }

    /// Lists the layouts again in an open list, after the plugins' answer.
    /// Whether a list of the layouts is drawn: the layout menu or the
    /// launcher.
    fn layouts_listed(&self) -> bool {
        self.layout_menu.is_some()
            || matches!(self.overlay, Some(ClientShellOverlay::CommandPalette(_)))
    }

    pub(super) fn refresh_layout_list(&mut self) {
        self.refresh_command_palette();
        let Some(menu) = self.layout_menu.as_ref() else {
            return;
        };
        if !matches!(
            menu.offers,
            super::layout_mouse::LayoutMenuFor::Layouts { .. }
        ) {
            return;
        }
        let (at, highlighted) = ((menu.x, menu.y), menu.highlighted);
        self.open_layout_list(at);
        if let Some(menu) = self.layout_menu.as_mut() {
            menu.highlighted = highlighted;
        }
    }

    /// Writes the shown layout to a new file in the layouts folder, draws
    /// it, and says where it is.
    pub(super) fn copy_layout(&mut self, outcome: &mut ClientShellInput) {
        let dir = crate::config::config_dir().join("layouts");
        self.copy_layout_into(&dir, outcome);
    }

    pub(super) fn copy_layout_into(
        &mut self,
        dir: &std::path::Path,
        outcome: &mut ClientShellInput,
    ) {
        let shown = self.chosen_layout_name().to_string();
        let Some(text) = self.layout_store.source(&shown).map(str::to_string) else {
            outcome.repaint |= self.push_endpoint_notice(
                ClientEndpointNoticeKind::Rejected,
                format!("layout-copy:{shown}"),
                "Layout not copied",
                format!("{shown} is a file already: edit it in {}", dir.display()),
            );
            return;
        };
        let written = std::fs::create_dir_all(dir).and_then(|()| {
            // Why create_new and a fresh scan each try: another client or
            // an editor can take the name after the last scan.
            for _ in 0..8 {
                self.layout_store.scan(dir);
                let name = self.layout_store.free_copy_name(&shown);
                let file = dir.join(format!("{name}.toml"));
                // Why checked as well: the copy must land in the folder
                // whatever the name held.
                if file.parent() != Some(dir) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("{name} is not a file name"),
                    ));
                }
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&file)
                {
                    Ok(mut created) => {
                        std::io::Write::write_all(&mut created, text.as_bytes())?;
                        return Ok((name, file));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            }
            Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "every free name was taken while copying",
            ))
        });
        let (name, file) = match written {
            Ok(written) => written,
            Err(error) => {
                outcome.repaint |= self.push_endpoint_notice(
                    ClientEndpointNoticeKind::Rejected,
                    format!("layout-copy:{shown}"),
                    "Layout not copied",
                    format!("{}: {error}", dir.display()),
                );
                return;
            }
        };
        self.layout_store.scan(dir);
        self.run_layout_command(&Command::Layout(name), outcome);
        outcome.repaint |= self.push_endpoint_notice(
            ClientEndpointNoticeKind::Written,
            format!("layout-copy:{shown}"),
            "Layout copied",
            file.display().to_string(),
        );
    }

    /// Runs a layout command from a key, a plugin button or the menu.
    pub(super) fn run_layout_command(&mut self, command: &Command, outcome: &mut ClientShellInput) {
        match command {
            Command::Layout(name) => {
                self.layout_override = Some(name.clone());
                self.persist_layout_choice(outcome);
                self.apply_layout(outcome);
            }
            Command::NextLayout => {
                let next = self.layout_store.next_after(self.chosen_layout_name());
                self.layout_override = Some(next);
                self.persist_layout_choice(outcome);
                self.apply_layout(outcome);
            }
            Command::Overlay(id) => {
                self.layout_overlay = if self.layout_overlay.as_deref() == Some(id) {
                    None
                } else {
                    Some(id.clone())
                };
                outcome.repaint = true;
            }
            Command::Stack { stack, child } => self.show_layout_stack_child(stack, child, outcome),
            Command::Collapse(stack) => {
                if let Some(shown) = self.screen_layout.as_mut() {
                    shown.choices.toggle_fold(stack);
                    self.layout_changed_regions(outcome);
                }
            }
        }
    }

    /// Shows `child` of `stack`. In a stack of the spaces and the files,
    /// picking either moves the layer.
    pub(super) fn show_layout_stack_child(
        &mut self,
        stack: &str,
        child: &str,
        outcome: &mut ClientShellInput,
    ) {
        let files_layer = self.layout_files_layer();
        let Some(shown) = self.screen_layout.as_mut() else {
            return;
        };
        shown.choices.unfold(stack);
        let layer = shown
            .layout
            .find_anywhere(stack)
            .and_then(|node| node.layer_children())
            .map(|(spaces, files)| (spaces.to_string(), files.to_string()));
        match layer {
            Some((spaces, files)) => {
                shown.choices.clear_layer_pick(stack);
                if child == files && !files_layer {
                    self.open_file_viewer(outcome);
                } else if child == spaces && files_layer {
                    self.hide_files();
                } else if child != spaces && child != files {
                    if let Some(shown) = self.screen_layout.as_mut() {
                        shown.choices.pick_in_layer(stack, child, files_layer);
                    }
                }
            }
            None => shown.choices.show(stack, child),
        }
        self.layout_changed_regions(outcome);
    }

    /// A pick moved parts: repaint, and resize the terminals when theirs
    /// moved.
    pub(super) fn layout_changed_regions(&mut self, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        if self.last_composed_size.is_some() {
            self.invalidate_pane_surface();
            outcome.resize = true;
        }
    }

    /// The plugin views the last frame drew, by `<plugin.id>.<view.id>`.
    fn shown_plugin_views(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .layout_hits
            .iter()
            .chain(self.layout_overlay_hits.iter())
            .flat_map(|cut| cut.slots.iter())
            .filter_map(|slot| match &slot.view {
                ViewRef::Plugin { plugin_id, view_id } => Some(format!("{plugin_id}.{view_id}")),
                ViewRef::Builtin(_) => None,
            })
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// The server and boot whose plugins the cache holds.
    pub(super) fn layout_plugins_owner(&self) -> Option<(&ClientEndpointId, &str)> {
        self.layout_plugins
            .owner
            .as_ref()
            .map(|(endpoint, boot)| (endpoint, boot.as_str()))
    }

    fn poll_layout_plugins(&mut self, now: Instant, outcome: &mut ClientShellInput) {
        let endpoint_id = self.active_endpoint_id.clone();
        let Some(boot_id) = self.endpoint_boot_id(&endpoint_id).map(str::to_owned) else {
            return;
        };
        let owner = Some((endpoint_id.clone(), boot_id));
        if self.layout_plugins.owner != owner {
            // Why everything goes: another server has other plugins, and a
            // restarted one counts revisions from zero again.
            self.layout_plugins = LayoutPlugins {
                owner,
                wanted: self.layout_plugins.wanted,
                ..LayoutPlugins::default()
            };
            if !self.layout_store.set_plugin_layouts(Vec::new()).is_empty() {
                self.apply_layout(outcome);
            }
        }
        if std::mem::take(&mut self.layout_plugins.resize_pending) {
            outcome.repaint = true;
            outcome.resize = true;
        }
        if !self.endpoint_query_ready(&endpoint_id) {
            return;
        }
        let methods_known = self
            .endpoints
            .iter()
            .any(|endpoint| endpoint.endpoint_id == endpoint_id && endpoint.methods.is_some());
        if methods_known
            && !self.layout_plugins.listed
            && !self.endpoint_advertises(&endpoint_id, "plugin.layout.list")
        {
            // Why counted as listed: a server without plugin layouts will
            // never answer, and a missing layout must still be reported.
            self.layout_plugins.listed = true;
            self.apply_layout(outcome);
            return;
        }
        if let Some(layout) = self.layout_plugins.to_read.pop() {
            self.query_endpoint(
                &endpoint_id,
                Method::PluginLayoutRead(PluginLayoutReadParams { layout }),
                EndpointQueryKind::PluginLayout,
                outcome,
            );
            return;
        }
        // Why the turn passes on when nothing went: a server without plugin
        // layouts would otherwise take every listing turn from the views.
        if self.layout_plugins.cache.layouts_due(now)
            && self.query_endpoint(
                &endpoint_id,
                Method::PluginLayoutList(EmptyParams::default()),
                EndpointQueryKind::PluginLayoutList,
                outcome,
            )
        {
            return;
        }
        let mut waiting: Vec<String> = self
            .shown_plugin_views()
            .into_iter()
            .filter(|view| {
                self.layout_plugins
                    .answered_at
                    .get(view)
                    .is_none_or(|at| now.saturating_duration_since(*at) >= VIEW_INTERVAL)
            })
            .collect();
        // Why never-read, then oldest first: on a slow lane the first
        // names would otherwise take every turn.
        waiting.sort_by_key(|view| self.layout_plugins.answered_at.get(view).copied());
        // Why one at a time: the lane to a server carries one query, and
        // the next tick sends the next.
        if let Some(params) = self
            .layout_plugins
            .cache
            .reads_due(&waiting, now)
            .into_iter()
            .next()
        {
            let view = params.view.clone();
            if !self.query_endpoint(
                &endpoint_id,
                Method::PluginViewRead(params),
                EndpointQueryKind::PluginView(view.clone()),
                outcome,
            ) {
                self.layout_plugins.cache.release(&view);
            }
            // Why the rest are let go: `reads_due` marks every view it
            // returns as asked, and only the first went.
            for other in &waiting {
                if *other != view {
                    self.layout_plugins.cache.release(other);
                }
            }
        }
    }

    pub(super) fn receive_plugin_layout_list(
        &mut self,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> bool {
        let Ok(ResponseResult::PluginLayoutList { layouts }) = result else {
            return false;
        };
        let (removed, to_read) = self.layout_plugins.cache.take_layout_list(&layouts);
        // Why read on later ticks: an answer cannot send a query.
        self.layout_plugins.to_read = to_read;
        let first = !std::mem::replace(&mut self.layout_plugins.listed, true);
        if removed || (first && self.layout_plugins.to_read.is_empty()) {
            self.layout_store
                .set_plugin_layouts(self.layout_plugins.cache.layout_list());
            self.refresh_layout_list();
            return self.apply_layout_from_answer() || self.layouts_listed();
        }
        false
    }

    pub(super) fn receive_plugin_layout(
        &mut self,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> bool {
        let Ok(ResponseResult::PluginLayout { layout, text }) = result else {
            return false;
        };
        self.take_plugin_layout(layout, text)
    }

    fn take_plugin_layout(&mut self, info: PluginLayoutInfo, text: String) -> bool {
        if !self.layout_plugins.cache.take_layout(info, text) {
            return false;
        }
        self.layout_store
            .set_plugin_layouts(self.layout_plugins.cache.layout_list());
        self.refresh_layout_list();
        self.apply_layout_from_answer() || self.layouts_listed()
    }

    /// Applies the chosen layout from a server's answer, which has no input
    /// outcome; a resize it needs waits for the next tick.
    fn apply_layout_from_answer(&mut self) -> bool {
        let mut outcome = ClientShellInput::default();
        self.apply_layout(&mut outcome);
        self.layout_plugins.resize_pending |= outcome.resize;
        outcome.repaint
    }

    pub(super) fn receive_plugin_view(
        &mut self,
        view: &str,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> bool {
        self.layout_plugins
            .answered_at
            .insert(view.to_string(), Instant::now());
        match result {
            Ok(ResponseResult::PluginView { view: snapshot }) => {
                let changed =
                    self.layout_plugins
                        .cache
                        .view(view)
                        .is_none_or(|held: &PluginViewSnapshot| {
                            // Why the error and state too: a read that comes back
                            // at the same revision clears a timeout's error.
                            held.revision != snapshot.revision
                                || held.error != snapshot.error
                                || held.state != snapshot.state
                        });
                self.layout_plugins.cache.take_view(snapshot);
                changed
            }
            Ok(_) => {
                self.layout_plugins.cache.release(view);
                false
            }
            Err(error) => {
                // Why only a refusal waits: a lost answer is asked again.
                if error.code.as_deref() == Some("endpoint_cancelled")
                    || error.code.as_deref() == Some("stale_boot")
                {
                    self.layout_plugins.cache.release(view);
                    false
                } else {
                    self.layout_plugins
                        .cache
                        .view_failed(view, error.message, Instant::now());
                    true
                }
            }
        }
    }
}

/// What the terminal leaves out of a layout, for the notice.
pub(super) fn skipped_parts(layout: &Layout) -> Vec<String> {
    let mut skipped = Vec::new();
    if layout.fonts != Default::default() {
        skipped.push("fonts".to_string());
    }
    if layout.window != Default::default() {
        skipped.push("window look".to_string());
    }
    // Why not the title bar: the terminal's own window title stands in
    // for it, so nothing the layout shows goes missing.
    let title_bar = ViewRef::Builtin(BuiltinView::TitleBar).name();
    skipped.extend(
        layout
            .left_out(Client::Terminal)
            .into_iter()
            .filter(|part| *part != title_bar),
    );
    let window_keys: Vec<&str> = layout
        .keys
        .iter()
        .filter(|binding| !super::layout_keys::terminal_types(&binding.keys))
        .map(|binding| binding.keys.as_str())
        .collect();
    if !window_keys.is_empty() {
        skipped.push(format!("keys {}", window_keys.join(" ")));
    }
    skipped
}
