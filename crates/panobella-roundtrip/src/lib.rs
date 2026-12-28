#![forbid(unsafe_code)]
//! Roundtrip/interop helpers for external editor handoff workflows.
//!
//! This crate is shared by the CLI and the desktop app.

pub mod handoff_manifest;
pub mod handoff_roundtrip;
pub mod interop_pixel_hash;
pub mod layers_bridge_photoshop;
pub mod layers_export;
pub mod layers_manifest;
pub mod layers_roundtrip;
mod manifest_paths;
