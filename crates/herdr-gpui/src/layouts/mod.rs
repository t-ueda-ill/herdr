//! Window layouts: the shared model and reading, the window's built-in
//! layout, and where the files live.

pub use herdr::screen_layout::model;
#[cfg(test)]
pub use herdr::screen_layout::parse;

pub mod defaults;
pub mod store;
