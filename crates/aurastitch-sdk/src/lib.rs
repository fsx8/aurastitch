//! AuraStitch SDK.
//!
//! This crate provides a small, intentionally stable, embeddable API surface.
//!
//! Stability policy:
//! - The `aurastitch_sdk::v1` module is the stable API surface.
//! - Breaking changes to `v1` require a major version bump of this crate.
//! - New functionality is added in a backward-compatible way under `v1`, or via `v2`.
//!
//! Determinism and threading:
//! - Given identical inputs (project JSON + image bytes + plugin/output versions), SDK operations
//!   are intended to be deterministic.
//! - Types exposed by `v1` avoid global mutable state. You may create and use independent `Sdk`
//!   instances from multiple threads.
//!
//! ```no_run
//! use std::path::PathBuf;
//! use aurastitch_sdk::v1::{project::Project, render::RenderConfig, Sdk};
//!
//! let sdk = Sdk::new(PathBuf::from("./.aurastitch-cache"));
//! let project = Project::open("/path/to/project.json")?;
//! let report = sdk.render(&project, RenderConfig::default().out_dir("./out"))?;
//! println!("output={}", report.output_path);
//! # Ok::<(), anyhow::Error>(())
//! ```

#![forbid(unsafe_code)]

pub mod v1;
