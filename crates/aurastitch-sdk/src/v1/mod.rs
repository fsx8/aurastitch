//! Stable SDK surface (v1).

use std::path::PathBuf;

pub mod align;
pub mod export;
pub mod project;
pub mod render;

/// SDK result type.
pub type Result<T> = std::result::Result<T, Error>;

/// SDK error type.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Anyhow(#[from] anyhow::Error),
}

impl Error {
    /// Classify an opaque error into the SDK taxonomy, downcasting the anyhow
    /// chain once.
    ///
    /// Structured cancellation (`aurastitch_core::Error::Cancelled` and
    /// `aurastitch_engine::EngineError::Cancelled`) maps to
    /// [`Error::Cancelled`]; io/json errors map to their classes; everything
    /// else stays in [`Error::Anyhow`] (internal). The C ABI maps these
    /// classes mechanically onto its status codes.
    pub fn from_anyhow(err: anyhow::Error) -> Self {
        let cancelled = err.chain().any(|cause| {
            if let Some(e) = cause.downcast_ref::<aurastitch_core::Error>() {
                matches!(e, aurastitch_core::Error::Cancelled)
            } else if let Some(e) = cause.downcast_ref::<aurastitch_engine::EngineError>() {
                matches!(e, aurastitch_engine::EngineError::Cancelled { .. })
            } else {
                false
            }
        });
        if cancelled {
            return Error::Cancelled;
        }
        match err.downcast::<std::io::Error>() {
            Ok(io) => Error::Io(io),
            Err(err) => match err.downcast::<serde_json::Error>() {
                Ok(json) => Error::Json(json),
                Err(err) => Error::Anyhow(err),
            },
        }
    }
}

/// SDK context.
///
/// An `Sdk` is cheap to clone and can be used from multiple threads.
#[derive(Debug, Clone)]
pub struct Sdk {
    cache_dir: PathBuf,
    shared_cache: bool,
}

impl Sdk {
    /// Create a new SDK context.
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            shared_cache: false,
        }
    }

    /// Enable shared-cache mode (concurrent-writer safe, integrity-first).
    pub fn with_shared_cache(mut self, shared_cache: bool) -> Self {
        self.shared_cache = shared_cache;
        self
    }

    /// Compute alignment artifacts.
    pub fn align(
        &self,
        project: &project::Project,
        opts: align::AlignOptions,
    ) -> Result<align::AlignmentResult> {
        align::align_project(&self.cache_dir, self.shared_cache, project, opts)
    }

    /// Render and export a panorama according to the project output settings.
    ///
    /// Note: the `Sdk`-level `shared_cache` flag (see [`Sdk::with_shared_cache`])
    /// always overrides the `RenderConfig::shared_cache` field of the passed
    /// config.
    pub fn render(
        &self,
        project: &project::Project,
        cfg: render::RenderConfig,
    ) -> Result<aurastitch_engine::EngineReportV1> {
        render::render_project(&self.cache_dir, self.shared_cache, project, cfg)
    }

    /// Export an output image from a tile store written by the engine.
    pub fn export_from_tiles(
        &self,
        cfg: export::ExportFromTilesConfig,
    ) -> Result<export::ExportFromTilesReport> {
        export::export_from_tiles(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdk_is_send_sync_clone() {
        fn assert_send_sync_clone<T: Send + Sync + Clone>() {}
        assert_send_sync_clone::<Sdk>();
    }
}
