//! Per-domain Tauri command modules.
//!
//! Each module owns its `#[tauri::command(rename_all = "snake_case")]` handlers, their response structs,
//! and the domain-local helpers they call. Command names are contract (the
//! frontend bridge and `ipc.rs` `POLICIES` key on them); bodies move verbatim
//! from the former `main.rs` monolith with no behavior change.
//!
//! Response structs shared across domains live beside the service that
//! constructs them (`services::session`, `services::preview`,
//! `services::batch_list`, `services::monitor`); everything else lives in the
//! domain module with its commands.

pub(crate) mod app_session;
pub(crate) mod batch;
pub(crate) mod batch_builder;
pub(crate) mod cache;
pub(crate) mod camera_db;
pub(crate) mod control_points;
pub(crate) mod crash;
pub(crate) mod create_output;
pub(crate) mod dialogs_system;
pub(crate) mod editor;
#[cfg(test)]
mod editor_undo_tests;
pub(crate) mod geometry;
pub(crate) mod grants;
pub(crate) mod grid;
pub(crate) mod help;
pub(crate) mod integrations;
pub(crate) mod jobs;
pub(crate) mod lens;
pub(crate) mod masks;
pub(crate) mod metadata;
pub(crate) mod patches;
pub(crate) mod preview;
pub(crate) mod project_lifecycle;
pub(crate) mod project_properties;
pub(crate) mod recipes;
pub(crate) mod response_curve;
pub(crate) mod seam_constraints;
pub(crate) mod seam_spots;
pub(crate) mod settings;
pub(crate) mod tutorial;

// Domains are listed here.
