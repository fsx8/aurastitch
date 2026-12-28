//! Shared non-command logic extracted from the former `main.rs` monolith.
//! Services are plain crate-internal modules: no `#[tauri::command(rename_all =
//! "snake_case")]` attributes live here, handlers stay thin and delegate into
//! these functions.

pub(crate) mod batch_list;
pub(crate) mod diag;
pub(crate) mod dirs;
pub(crate) mod framing;
pub(crate) mod fs;
pub(crate) mod hooks;
pub(crate) mod launch;
pub(crate) mod monitor;
pub(crate) mod pipeline;
pub(crate) mod preview;
pub(crate) mod project;
pub(crate) mod project_sanitize;
pub(crate) mod session;
pub(crate) mod session_runtime;
