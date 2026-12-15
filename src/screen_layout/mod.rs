//! Screen layouts: a tree of rows, columns and stacks holding views, read
//! from TOML and shared by the clients. Why not `layout`: the server's
//! `layout.*` methods split panes, which is another thing.

pub mod edit;
pub mod model;
pub mod parse;
pub mod plugin_cache;
pub mod resolve;
pub mod store;
