use super::*;

pub(super) fn merged_config_diagnostic(
    local: Option<&str>,
    endpoint: Option<&str>,
) -> Option<String> {
    match (local, endpoint) {
        (Some(local), Some(endpoint)) if local == endpoint => {
            Some(format!("client + endpoint: {local}"))
        }
        (Some(local), Some(endpoint)) => Some(format!("client: {local}\nendpoint: {endpoint}")),
        (Some(local), None) => Some(local.to_owned()),
        (None, Some(endpoint)) => Some(endpoint.to_owned()),
        (None, None) => None,
    }
}

impl ClientShellState {
    pub(super) fn refresh_host_palette(&mut self) -> bool {
        let effective = crate::app::client_palette_for_appearance(
            &self.config.theme_runtime,
            self.host_appearance,
            &self.host_theme,
        );
        let preview = if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
            settings
                .original_theme_name
                .clone_from(&self.config.theme_runtime.manual_name);
            settings.original_palette = effective.clone();
            settings.theme_preview.as_deref()
        } else {
            None
        };
        let palette = if let Some(name) = preview {
            self.config.theme_name = name.to_owned();
            crate::app::client_palette_for_theme(&self.config.theme_runtime, name, &self.host_theme)
        } else {
            effective
        };
        // Why against the base: the shown palette carries the layout's
        // colours, and the host's change goes under them.
        let base = self
            .layout_base_palette
            .as_ref()
            .unwrap_or(&self.config.palette);
        if *base == palette {
            return false;
        }
        self.set_theme_palette(palette);
        true
    }

    /// Shows a theme's palette with the chosen layout's colours over it.
    pub(super) fn set_theme_palette(&mut self, palette: crate::app::state::Palette) {
        self.layout_base_palette = None;
        self.config.palette = palette;
        self.apply_layout_colors();
    }

    pub(super) fn set_local_config_diagnostic(&mut self, diagnostic: Option<String>) {
        self.local_config_diagnostic = diagnostic;
        self.config_diagnostic = merged_config_diagnostic(
            self.local_config_diagnostic.as_deref(),
            self.snapshot
                .as_deref()
                .and_then(|snapshot| snapshot.config_diagnostic.as_deref()),
        );
    }

    /// Unrestored saved entries are older than live tabs, so they come first
    /// and are the ones dropped by the per-endpoint cap.
    pub(super) fn persisted_investigations(&self) -> Vec<investigation::SavedInvestigation> {
        let entries = self
            .workbench
            .saved
            .iter()
            .cloned()
            .chain(self.workbench.tabs.iter().filter_map(|t| t.save()))
            .collect();
        investigation::retain_newest_per_endpoint(
            entries,
            investigation::SAVED_INVESTIGATIONS_PER_ENDPOINT,
        )
    }

    /// Saves the chrome preferences and leaves the layout pick and sizes in
    /// the file as they are. Why not this client's: another client attached
    /// to the same server may have changed them since, and this write is
    /// about something else.
    pub(super) fn persist_chrome_preferences(&mut self, outcome: &mut ClientShellInput) {
        self.store_chrome_preferences(|_, _| {}, outcome);
    }

    /// Takes the saved and recent searches as the file has them now. Why
    /// read again: another client attached to the same server may have
    /// saved or forgotten one since this client started.
    pub(super) fn reload_search_memory(&mut self) {
        if let Some(path) = &self.config.preferences_path {
            self.search_memory = preferences::load(path).unwrap_or_default().search_memory;
        }
    }

    /// Changes the saved and recent searches as the file has them now, and
    /// saves them. Every other write leaves the file's searches as they are.
    pub(super) fn persist_search_memory(
        &mut self,
        edit: impl FnOnce(&mut crate::api::search::SearchMemory),
        outcome: &mut ClientShellInput,
    ) {
        self.reload_search_memory();
        edit(&mut self.search_memory);
        let memory = self.search_memory.clone();
        self.store_chrome_preferences(move |_, saved| saved.search_memory = memory, outcome);
    }

    /// Saves the chrome preferences with this client's layout pick.
    pub(super) fn persist_layout_choice(&mut self, outcome: &mut ClientShellInput) {
        self.store_chrome_preferences(
            |state, saved| {
                saved.layout =
                    state
                        .layout_override
                        .clone()
                        .map(|name| preferences::SavedLayoutChoice {
                            name,
                            over: state.config.layout.clone(),
                        });
            },
            outcome,
        );
    }

    /// Saves the chrome preferences with the sizes of layout `name` from a
    /// drag: `dragged` goes over the file's, and each of `held`, given as
    /// (size this client knew before, size now), only where the file still
    /// has the size known before. Why the held ones only then: they are
    /// this client's view of children the drag kept still, and another
    /// client attached to the same server may have dragged them since.
    pub(super) fn persist_layout_sizes(
        &mut self,
        name: &str,
        dragged: Option<(String, u16)>,
        held: std::collections::BTreeMap<String, (Option<u16>, u16)>,
        outcome: &mut ClientShellInput,
    ) {
        self.store_chrome_preferences(
            |_, saved| {
                let sizes = saved.layout_sizes.entry(name.to_string()).or_default();
                for (child, (before, cells)) in held {
                    if sizes.get(&child).copied() == before {
                        sizes.insert(child, cells);
                    }
                }
                sizes.extend(dragged);
            },
            outcome,
        );
    }

    /// Writes the chrome preferences from this client, with the layout
    /// parts as the file has them until `edit` changes them.
    fn store_chrome_preferences(
        &mut self,
        edit: impl FnOnce(&Self, &mut preferences::ClientChromePreferences),
        outcome: &mut ClientShellInput,
    ) {
        let Some(path) = self.config.preferences_path.clone() else {
            return;
        };
        let on_disk = preferences::load(&path).unwrap_or_default();
        let mut collapsed_groups = self.collapsed_groups.iter().cloned().collect::<Vec<_>>();
        collapsed_groups.sort();
        let mut remote_collapsed_groups = self
            .remote_collapsed_groups
            .iter()
            .filter_map(|(endpoint_id, groups)| {
                let ClientEndpointId::Ssh(profile_id) = endpoint_id else {
                    return None;
                };
                let mut collapsed_groups = groups.iter().cloned().collect::<Vec<_>>();
                collapsed_groups.sort();
                (!collapsed_groups.is_empty()).then(|| preferences::ClientRemoteCollapsedGroups {
                    profile_id: profile_id.to_string(),
                    collapsed_groups,
                })
            })
            .collect::<Vec<_>>();
        remote_collapsed_groups.sort_by(|left, right| left.profile_id.cmp(&right.profile_id));
        let mut preferences = preferences::ClientChromePreferences {
            investigations: self.persisted_investigations(),
            sidebar_width: self.sidebar_width_manual.then_some(self.sidebar_width),
            files_sidebar_width: self.files_sidebar_width,
            sidebar_section_split: self
                .sidebar_section_split_manual
                .then_some(self.sidebar_section_split),
            sidebar_collapsed: self
                .sidebar_collapsed_manual
                .then_some(self.sidebar_collapsed),
            agent_panel_sort: self
                .agent_panel_sort_manual
                .then_some(self.config.agent_panel_sort),
            agent_usage_style: self
                .agent_usage_style_manual
                .then_some(self.config.agent_usage_style),
            collapsed_groups,
            remote_collapsed_groups,
            open_picker: (!self.open_picker_memory.is_empty())
                .then(|| self.open_picker_memory.clone()),
            files_placement: self.workbench.placement.save(),
            hide_files_details: self.workbench.hide_details.then_some(true),
            recording: super::recording::saved_choices(&self.recording_choices),
            layout: on_disk.layout,
            layout_sizes: on_disk.layout_sizes,
            search_memory: on_disk.search_memory,
        };
        edit(self, &mut preferences);
        if let Err(error) = preferences::store(&path, preferences) {
            self.set_endpoint_error(error);
            outcome.repaint = true;
        }
    }

    /// Forgets a command's pick once `[ui] layout` moved from `before`.
    /// Why a changed `[ui] layout` wins over a command's pick: the user just
    /// wrote which layout they want. Why the file's pick only when it was
    /// made over another `[ui] layout`: another client attached to the same
    /// server may have read this config first and picked under it.
    pub(super) fn config_layout_written(
        &mut self,
        before: Option<&str>,
        outcome: &mut ClientShellInput,
    ) {
        if self.config.layout.as_deref() == before {
            return;
        }
        self.layout_override = None;
        self.store_chrome_preferences(
            |state, saved| {
                if saved
                    .layout
                    .as_ref()
                    .is_some_and(|choice| choice.over != state.config.layout)
                {
                    saved.layout = None;
                }
            },
            outcome,
        );
    }

    /// Reads the config again. True when the chosen layout moved the
    /// terminals, which then need a new surface even at the same size.
    pub(crate) fn reload_client_config(&mut self) -> bool {
        let mut moved = false;
        match crate::config::load_live_config() {
            Ok(loaded) => {
                let chosen_layout = self.config.layout.clone();
                let agent_panel_sort = self.config.agent_panel_sort;
                let agent_usage_style = self.config.agent_usage_style;
                let diagnostics = self.config.apply_live_config(
                    &loaded.config,
                    &loaded.diagnostics,
                    &loaded.invalid_sections,
                );
                self.refresh_help_files();
                // Why forgotten here: the reload put the theme's palette
                // back, so the base saved under the layout's colours is old.
                self.layout_base_palette = None;
                self.refresh_host_palette();
                if !self.sidebar_width_manual {
                    self.sidebar_width = self.config.sidebar_width;
                }
                if self.agent_panel_sort_manual {
                    self.config.agent_panel_sort = agent_panel_sort;
                }
                if self.agent_usage_style_manual {
                    self.config.agent_usage_style = agent_usage_style;
                }
                self.set_local_config_diagnostic(self.config.local_config_diagnostic(&diagnostics));
                // Why again: the reload put the theme's palette back, and
                // may have bound a layout key or chosen another layout.
                let mut outcome = ClientShellInput::default();
                self.config_layout_written(chosen_layout.as_deref(), &mut outcome);
                self.apply_layout_colors();
                self.apply_layout(&mut outcome);
                moved = outcome.resize;
                self.bind_layout_keys(&mut outcome);
                if let Some(snapshot) = self.snapshot.as_deref() {
                    let profile = snapshot.server_keybindings_toml.clone();
                    let commands = snapshot.commands.clone();
                    if let Err(err) = self
                        .config
                        .apply_snapshot_keybindings(profile.as_deref(), &commands)
                    {
                        self.set_endpoint_error(err);
                    }
                }
            }
            Err(diagnostics) => {
                self.set_local_config_diagnostic(self.config.local_config_diagnostic(&diagnostics));
            }
        }
        self.reconcile_input_source();
        moved
    }
}

impl ClientShellConfig {
    pub(crate) fn from_config(config: &Config) -> Self {
        let theme_runtime = crate::app::client_theme_runtime_from_config(config);
        Self {
            sidebar_width: config.ui.sidebar_width,
            sidebar_min_width: config.ui.sidebar_min_width,
            sidebar_max_width: config.ui.sidebar_max_width,
            sidebar_start_collapsed: config.ui.sidebar_start_collapsed,
            sidebar_collapsed_mode: config.ui.sidebar_collapsed_mode,
            mobile_width_threshold: config.ui.mobile_width_threshold,
            tab_bar_position: config.ui.tab_bar_position,
            hide_tab_bar_when_single_tab: config.ui.hide_tab_bar_when_single_tab,
            layout: config.ui.layout.clone(),
            spaces: config.ui.sidebar.spaces.clone(),
            agents: config.ui.sidebar.agents.clone(),
            agent_panel_sort: config.ui.agent_panel_sort,
            agent_usage_style: config.ui.agent_usage_style,
            status_indicators: config.ui.status_indicators,
            sound_enabled: config.ui.sound.enabled,
            toast_delivery: config.ui.toast.delivery,
            toast_delay_seconds: config.ui.toast.delay_seconds,
            toast_position: config.ui.toast.herdr.position,
            copy_on_select: config.ui.copy_on_select,
            clipboard_toast_enabled: config.ui.toast.clipboard.enabled,
            clipboard_toast_position: config.ui.toast.clipboard.position,
            theme_name: theme_runtime.manual_name.clone(),
            theme_runtime,
            palette: crate::app::client_palette_from_config(config),
            keybinds: config
                .live_keybinds_with_diagnostics()
                .map(|(keybinds, _diagnostics)| keybinds)
                .unwrap_or_else(|_diagnostics| LiveKeybindConfig {
                    prefix: config.prefix_keys(),
                    keybinds: config.keybinds(),
                }),
            local_keys: config.keys.clone(),
            keybinding_source: ClientShellKeybindingSource::Local,
            prompt_new_tab_name: config.ui.prompt_new_tab_name,
            prompt_new_workspace_name: config.ui.prompt_new_workspace_name,
            confirm_close: config.ui.confirm_close,
            assist_product: config.ui.assist_product,
            file_viewer_show_hidden: config.ui.file_viewer_show_hidden,
            file_viewer_show_ignored: config.ui.file_viewer_show_ignored,
            file_workbench_keys: config.ui.file_workbench_keys.clone(),
            files_details: crate::config::DetailsTemplates::from_config(&config.ui.files.details),
            mouse_capture: config.ui.mouse_capture,
            mouse_scroll_lines: config.ui.mouse_scroll_lines(),
            right_click_passthrough_modifiers: config.ui.right_click_passthrough_modifiers(),
            redraw_on_focus_gained: config.ui.redraw_on_focus_gained,
            switch_ascii_input_source_in_prefix: config
                .experimental
                .switch_ascii_input_source_in_prefix,
            local_config_path: crate::config::config_path(),
            preferences_path: None,
            preferences: preferences::ClientChromePreferences::default(),
            startup_config_diagnostic: None,
            startup_onboarding: false,
        }
    }

    pub(crate) fn with_startup_config_diagnostic(mut self, diagnostic: Option<String>) -> Self {
        self.startup_config_diagnostic = diagnostic;
        self
    }

    pub(crate) fn with_startup_onboarding(mut self, show: bool) -> Self {
        self.startup_onboarding = show;
        self
    }

    pub(crate) fn with_keybinding_source(mut self, source: ClientShellKeybindingSource) -> Self {
        self.keybinding_source = source;
        self.keybinds.keybinds.custom_commands.clear();
        self
    }

    pub(crate) fn uses_endpoint_keybindings(&self) -> bool {
        self.keybinding_source == ClientShellKeybindingSource::Endpoint
    }

    pub(super) fn local_config_diagnostic(&self, diagnostics: &[String]) -> Option<String> {
        if self.uses_endpoint_keybindings() {
            crate::config::config_diagnostic_summary_without_keybindings(diagnostics)
        } else {
            crate::config::config_diagnostic_summary(diagnostics)
        }
    }

    pub(crate) fn with_local_endpoint(self, socket_path: &std::path::Path) -> Self {
        self.with_preferences_path(preferences::path_for_local_endpoint(socket_path))
    }

    pub(crate) fn with_process_endpoint_preferences(self, socket_path: &std::path::Path) -> Self {
        self.with_endpoint_preferences(
            socket_path,
            std::env::var(crate::remote::REMOTE_PREFERENCES_ENV_VAR)
                .ok()
                .as_deref(),
        )
    }

    pub(crate) fn with_endpoint_preferences(
        self,
        socket_path: &std::path::Path,
        remote_identity: Option<&str>,
    ) -> Self {
        let identity = remote_identity
            .and_then(|value| serde_json::from_str::<(String, String)>(value).ok())
            .filter(|(target, session)| !target.is_empty() && !session.is_empty());
        match identity {
            Some((target, session)) => {
                self.with_preferences_path(preferences::path_for_remote_endpoint(&target, &session))
            }
            None => self.with_local_endpoint(socket_path),
        }
    }

    pub(super) fn with_preferences_path(mut self, path: std::path::PathBuf) -> Self {
        self.preferences = preferences::load(&path).unwrap_or_default();
        // Why dropped from the file too, not only here: kept there, the pick
        // would come back once `[ui] layout` returns to what it was picked
        // over. Why the loaded preferences are written back: they are the
        // file as it is, so nothing else in it moves.
        if self
            .preferences
            .layout
            .as_ref()
            .is_some_and(|choice| choice.over != self.layout)
        {
            self.preferences.layout = None;
            if let Err(error) = preferences::store(&path, self.preferences.clone()) {
                tracing::warn!(%error, "failed to forget a layout pick over another [ui] layout");
            }
        }
        self.preferences_path = Some(path);
        self
    }

    pub(super) fn apply_snapshot_keybindings(
        &mut self,
        profile: Option<&str>,
        commands: &[crate::protocol::ClientShellCommand],
    ) -> Result<(), String> {
        let mut keybinds = match self.keybinding_source {
            ClientShellKeybindingSource::Endpoint => crate::config::keybindings_from_profile_toml(
                profile.ok_or("endpoint did not publish its keybindings")?,
            )?,
            ClientShellKeybindingSource::RemoteLocal => return Ok(()),
            ClientShellKeybindingSource::Local => {
                let mut config = crate::config::Config {
                    keys: self.local_keys.clone(),
                    ..Default::default()
                };
                config.keys.command = commands
                    .iter()
                    .filter_map(|command| {
                        let action_type = match command.action {
                            crate::protocol::ClientShellCommandAction::Shell => {
                                crate::config::CommandKeybindType::Shell
                            }
                            crate::protocol::ClientShellCommandAction::Pane => {
                                crate::config::CommandKeybindType::Pane
                            }
                            crate::protocol::ClientShellCommandAction::Popup => {
                                crate::config::CommandKeybindType::Popup
                            }
                            crate::protocol::ClientShellCommandAction::PluginAction => {
                                crate::config::CommandKeybindType::PluginAction
                            }
                            crate::protocol::ClientShellCommandAction::Unknown => return None,
                        };
                        Some(crate::config::CommandKeybindConfig {
                            key: if command.binding_labels.len() == 1 {
                                crate::config::BindingConfig::One(command.binding_labels[0].clone())
                            } else {
                                crate::config::BindingConfig::Many(command.binding_labels.clone())
                            },
                            // The client never executes this field; preserve the opaque endpoint ID
                            // through the shared config collision resolver.
                            command: command.command_id.clone(),
                            action_type,
                            description: command.description.clone(),
                            width: None,
                            height: None,
                        })
                    })
                    .collect();
                config
                    .live_keybinds_with_diagnostics()
                    .map(|(keybinds, _diagnostics)| keybinds)
                    .map_err(|diagnostics| diagnostics.join("; "))?
            }
        };
        if self.keybinding_source == ClientShellKeybindingSource::Endpoint {
            for command in commands {
                let Ok(action) = command.action.try_into() else {
                    continue;
                };
                keybinds
                    .keybinds
                    .custom_commands
                    .push(crate::config::CustomCommandKeybind {
                        bindings: crate::config::ActionKeybinds::from_labels(
                            &command.binding_labels,
                        )?,
                        label: command.binding_label.clone(),
                        command: command.command_id.clone(),
                        action,
                        description: command.description.clone(),
                        width: None,
                        height: None,
                    });
            }
        }
        self.keybinds = keybinds;
        Ok(())
    }

    pub(super) fn apply_live_config(
        &mut self,
        config: &Config,
        load_diagnostics: &[String],
        invalid_sections: &[String],
    ) -> Vec<String> {
        let mut diagnostics = load_diagnostics.to_vec();
        let invalid_section =
            |section: &str| invalid_sections.iter().any(|invalid| invalid == section);

        if !invalid_section("keys")
            && self.keybinding_source != ClientShellKeybindingSource::Endpoint
        {
            match config.live_keybinds_with_diagnostics() {
                Ok((mut keybinds, keybind_diagnostics)) => {
                    self.local_keys = config.keys.clone();
                    if self.keybinding_source == ClientShellKeybindingSource::RemoteLocal {
                        keybinds.keybinds.custom_commands.clear();
                    }
                    self.keybinds = keybinds;
                    diagnostics.extend(keybind_diagnostics);
                }
                Err(keybind_diagnostics) => diagnostics.extend(
                    keybind_diagnostics
                        .into_iter()
                        .map(|diagnostic| format!("{diagnostic}; kept current keybinds")),
                ),
            }
        }

        if !invalid_section("ui") {
            if let Some(diagnostic) = config.invalid_sidebar_bounds_diagnostic() {
                diagnostics.push(format!("{diagnostic}; keeping previous [ui] settings"));
            } else {
                let ui = &config.ui;
                diagnostics.extend(ui.sound.diagnostics());
                diagnostics.extend(crate::config::files_details_diagnostics(&ui.files.details));
                self.sidebar_width = ui.sidebar_width;
                self.sidebar_min_width = ui.sidebar_min_width;
                self.sidebar_max_width = ui.sidebar_max_width;
                self.sidebar_collapsed_mode = ui.sidebar_collapsed_mode;
                self.mobile_width_threshold = ui.mobile_width_threshold;
                self.tab_bar_position = ui.tab_bar_position;
                self.hide_tab_bar_when_single_tab = ui.hide_tab_bar_when_single_tab;
                self.layout = ui.layout.clone();
                self.spaces = ui.sidebar.spaces.clone();
                self.agents = ui.sidebar.agents.clone();
                self.agent_panel_sort = ui.agent_panel_sort;
                self.agent_usage_style = ui.agent_usage_style;
                self.status_indicators = ui.status_indicators;
                self.sound_enabled = ui.sound.enabled;
                self.toast_delivery = ui.toast.delivery;
                self.toast_delay_seconds = ui.toast.delay_seconds;
                self.toast_position = ui.toast.herdr.position;
                self.copy_on_select = ui.copy_on_select;
                self.clipboard_toast_enabled = ui.toast.clipboard.enabled;
                self.clipboard_toast_position = ui.toast.clipboard.position;
                self.prompt_new_tab_name = ui.prompt_new_tab_name;
                self.prompt_new_workspace_name = ui.prompt_new_workspace_name;
                self.confirm_close = ui.confirm_close;
                self.assist_product = ui.assist_product;
                self.file_viewer_show_hidden = ui.file_viewer_show_hidden;
                self.file_viewer_show_ignored = ui.file_viewer_show_ignored;
                self.file_workbench_keys = ui.file_workbench_keys.clone();
                self.files_details =
                    crate::config::DetailsTemplates::from_config(&ui.files.details);
                self.mouse_capture = ui.mouse_capture;
                self.mouse_scroll_lines = ui.mouse_scroll_lines();
                self.right_click_passthrough_modifiers = ui.right_click_passthrough_modifiers();
                self.redraw_on_focus_gained = ui.redraw_on_focus_gained;
            }
        }

        if !invalid_section("theme") {
            self.theme_runtime = crate::app::client_theme_runtime_from_config(config);
            self.theme_name = self.theme_runtime.manual_name.clone();
            self.palette = crate::app::client_palette_from_config(config);
        }
        if !invalid_section("experimental") {
            self.switch_ascii_input_source_in_prefix =
                config.experimental.switch_ascii_input_source_in_prefix;
        }

        diagnostics
    }

    /// The widest the sidebar may be while it shows the files: as wide as
    /// leaves the terminals their minimum. Why not the configured maximum:
    /// it is sized for the space list, and the files want room for long
    /// names. Why never narrower than the space list's width: until the
    /// files are dragged, switching layers must not resize the terminals.
    pub(super) fn files_sidebar_max(&self, cols: u16, spaces_width: u16) -> u16 {
        let (min, max) =
            crate::config::validated_sidebar_bounds(self.sidebar_min_width, self.sidebar_max_width)
                .unwrap_or((18, 36));
        cols.saturating_sub(super::investigation::MIN_TERMINAL_COLS)
            .max(min)
            .max(spaces_width.clamp(min, max))
    }

    /// The columns the sidebar takes in a window `cols` wide.
    pub(super) fn sidebar_cells(
        &self,
        cols: u16,
        sidebar_collapsed: bool,
        sidebar_width: u16,
        sidebar_max: Option<u16>,
    ) -> u16 {
        if sidebar_collapsed {
            match self.sidebar_collapsed_mode {
                SidebarCollapsedModeConfig::Compact => 4,
                SidebarCollapsedModeConfig::Hidden => 0,
            }
        } else {
            let (min, max) = crate::config::validated_sidebar_bounds(
                self.sidebar_min_width,
                self.sidebar_max_width,
            )
            .unwrap_or((18, 36));
            sidebar_width.clamp(min, sidebar_max.unwrap_or(max).max(min))
        }
        .min(cols.saturating_sub(1))
    }

    /// The rows the tab bar takes: none in a one-row window or when the
    /// lone tab hides it.
    pub(super) fn tab_bar_height(&self, rows: u16, tab_count: usize) -> u16 {
        u16::from(rows > 1 && !(self.hide_tab_bar_when_single_tab && tab_count == 1))
    }

    pub(super) fn layout(
        &self,
        cols: u16,
        rows: u16,
        sidebar_collapsed: bool,
        tab_count: usize,
        sidebar_width: u16,
        sidebar_max: Option<u16>,
    ) -> ClientShellLayout {
        if cols <= self.mobile_width_threshold {
            let header_height = rows.min(2);
            return ClientShellLayout {
                sidebar: Rect::default(),
                tab_bar: Rect::default(),
                mobile_header: Rect::new(0, 0, cols, header_height),
                pane_surface: Rect::new(0, header_height, cols, rows.saturating_sub(header_height)),
                files_region: None,
                files_divider: Rect::default(),
            };
        }

        let sidebar_width = self.sidebar_cells(cols, sidebar_collapsed, sidebar_width, sidebar_max);
        let main = Rect::new(sidebar_width, 0, cols.saturating_sub(sidebar_width), rows);
        let tab_height = self.tab_bar_height(rows, tab_count);
        let (tab_bar, pane_surface) = match self.tab_bar_position {
            TabBarPositionConfig::Top => (
                Rect::new(main.x, 0, main.width, tab_height),
                Rect::new(
                    main.x,
                    tab_height,
                    main.width,
                    rows.saturating_sub(tab_height),
                ),
            ),
            TabBarPositionConfig::Bottom => (
                Rect::new(
                    main.x,
                    rows.saturating_sub(tab_height),
                    main.width,
                    tab_height,
                ),
                Rect::new(main.x, 0, main.width, rows.saturating_sub(tab_height)),
            ),
        };

        ClientShellLayout {
            sidebar: Rect::new(0, 0, sidebar_width, rows),
            tab_bar,
            mobile_header: Rect::default(),
            pane_surface,
            files_region: None,
            files_divider: Rect::default(),
        }
    }

    pub(crate) fn initial_surface_size(&self, cols: u16, rows: u16) -> ClientSurfaceSize {
        let sidebar_collapsed = self
            .preferences
            .sidebar_collapsed
            .unwrap_or(self.sidebar_start_collapsed);
        let (min_width, max_width) =
            crate::config::validated_sidebar_bounds(self.sidebar_min_width, self.sidebar_max_width)
                .unwrap_or((18, 36));
        let sidebar_width = self
            .preferences
            .sidebar_width
            .unwrap_or(self.sidebar_width)
            .clamp(min_width, max_width);
        let surface = self
            .layout(cols, rows, sidebar_collapsed, 0, sidebar_width, None)
            .pane_surface;
        ClientSurfaceSize {
            cols: surface.width.max(1),
            rows: surface.height.max(1),
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;

    #[test]
    fn live_reload_applies_client_owned_sections() {
        let mut shell = ClientShellConfig::from_config(&Config::default());
        let mut next = Config::default();
        next.ui.sidebar_width = 31;
        next.ui.tab_bar_position = TabBarPositionConfig::Bottom;
        next.ui.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
        next.ui.agent_usage_style = crate::protocol::UsageStyle::Countdown;
        next.ui.status_indicators = crate::config::StatusIndicatorStyle::Symbols;
        next.ui.sidebar.agents = toml::from_str("rows = [[{ token = 'machine', rules = [{ equals = 'Local', bold = true }] }]]\nrow_gap = 2").unwrap();
        next.keys.prefix = crate::config::BindingConfig::one("ctrl+a");

        let diagnostics = shell.apply_live_config(&next, &[], &[]);

        assert!(diagnostics.is_empty());
        assert_eq!(shell.sidebar_width, 31);
        assert_eq!(shell.tab_bar_position, TabBarPositionConfig::Bottom);
        assert_eq!(
            shell.agent_panel_sort,
            crate::config::AgentPanelSortConfig::Priority
        );
        assert_eq!(
            shell.agent_usage_style,
            crate::protocol::UsageStyle::Countdown
        );
        assert_eq!(
            shell.status_indicators,
            crate::config::StatusIndicatorStyle::Symbols
        );
        assert_eq!(shell.agents.row_gap, 2);
        assert_eq!(
            shell.agents.rows[0][0]
                .style_for_value("Local")
                .unwrap()
                .bold,
            Some(true)
        );
        let previous = shell.agents.clone();
        shell.apply_live_config(
            &Config::default(),
            &[],
            &["ui".to_owned(), "keys".to_owned()],
        );
        assert_eq!(shell.agents, previous);
        assert_eq!(
            shell.keybinds.prefix,
            vec![(KeyCode::Char('a'), KeyModifiers::CONTROL)]
        );
    }

    #[test]
    fn initial_surface_size_uses_persisted_endpoint_chrome() {
        let path = std::env::temp_dir().join(format!(
            "herdr-initial-shell-preferences-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        preferences::store(
            &path,
            preferences::ClientChromePreferences {
                sidebar_width: Some(31),
                sidebar_collapsed: Some(true),
                ..preferences::ClientChromePreferences::default()
            },
        )
        .expect("persist endpoint chrome");
        let config =
            ClientShellConfig::from_config(&Config::default()).with_preferences_path(path.clone());
        let initial = config.initial_surface_size(100, 30);
        let state = ClientShellState::new(config);
        assert_eq!(initial, state.surface_size(100, 30));
        std::fs::remove_file(path).expect("remove endpoint chrome");
    }

    #[test]
    fn live_reload_preserves_invalid_client_owned_sections() {
        let mut initial = Config::default();
        initial.ui.sidebar_width = 29;
        initial.keys.prefix = crate::config::BindingConfig::one("ctrl+x");
        let mut shell = ClientShellConfig::from_config(&initial);

        let mut invalid = Config::default();
        invalid.ui.sidebar_width = 35;
        invalid.keys.prefix = crate::config::BindingConfig::one("ctrl+a");
        let invalid_sections = vec!["ui".to_owned(), "keys".to_owned()];
        shell.apply_live_config(&invalid, &[], &invalid_sections);

        assert_eq!(shell.sidebar_width, 29);
        assert_eq!(
            shell.keybinds.prefix,
            vec![(KeyCode::Char('x'), KeyModifiers::CONTROL)]
        );
    }
}
