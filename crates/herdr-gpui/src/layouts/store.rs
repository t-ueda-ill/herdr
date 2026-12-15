//! The window's layouts: the shared store with the window's own built-in
//! layout, and the folder beside the window's settings.

use std::path::PathBuf;

pub use herdr::screen_layout::store::{Choice, LayoutStore, DEFAULT_NAME};

/// Where the user's layouts live: beside the window's settings.
pub fn dir() -> Option<PathBuf> {
    crate::settings::path().and_then(|file| file.parent().map(|dir| dir.join("layouts")))
}

/// A store holding the window's built-in layout.
pub fn new_store() -> LayoutStore {
    LayoutStore::new(
        super::defaults::DEFAULT_TOML,
        herdr::screen_layout::model::Client::Window,
        herdr::screen_layout::model::WINDOW_TAKEN_KEYS,
    )
    .with_presets(super::defaults::PRESETS)
}
