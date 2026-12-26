//! Editor state of the desktop app that does not affect renders: overlays and the
//! detail viewer.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum DetailViewerModeV1 {
    #[default]
    Zoom,
    Perspective,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum EditorPreviewModeV1 {
    #[default]
    DisplayReferred,
    TrueHdr,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetailViewerStateV1 {
    #[serde(default)]
    pub mode: DetailViewerModeV1,
    /// Zoom factor for the detail viewer patch (e.g. 1.0, 2.0, 4.0, 8.0).
    #[serde(default = "default_detail_zoom")]
    pub zoom: f32,
    /// Preferred contributing source image id (best-effort; may be absent at a location).
    #[serde(default)]
    pub source_image_id: Option<u32>,
}

fn default_detail_zoom() -> f32 {
    4.0
}

impl Default for DetailViewerStateV1 {
    fn default() -> Self {
        Self {
            mode: DetailViewerModeV1::default(),
            zoom: default_detail_zoom(),
            source_image_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct EditorPostProcessStateV1 {
    #[serde(default)]
    pub preview_mode: EditorPreviewModeV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditorOverlayPrefsV1 {
    #[serde(default = "default_overlay_grid_enabled")]
    pub grid_enabled: bool,
    #[serde(default = "default_overlay_grid_density")]
    pub grid_density: u32,
    #[serde(default = "default_overlay_horizon_enabled")]
    pub horizon_enabled: bool,

    #[serde(default)]
    pub seam_overlay_enabled: bool,
    #[serde(default = "default_seam_overlay_mode")]
    pub seam_overlay_mode: String, // "lines"|"regions"
    #[serde(default)]
    pub mask_overlay_enabled: bool,

    #[serde(default)]
    pub exposure_overlay_enabled: bool,
    #[serde(default = "default_exposure_overlay_mode")]
    pub exposure_overlay_mode: String, // "ev"

    #[serde(default)]
    pub ghost_overlay_enabled: bool,

    #[serde(default)]
    pub cost_overlay_enabled: bool,

    /// Parallax guidance debug overlay.
    #[serde(default)]
    pub parallax_overlay_enabled: bool,
    #[serde(default = "default_parallax_overlay_mode")]
    pub parallax_overlay_mode: String, // "axis"|"confidence"|"stress"
}

fn default_seam_overlay_mode() -> String {
    "lines".to_string()
}

fn default_exposure_overlay_mode() -> String {
    "ev".to_string()
}

fn default_parallax_overlay_mode() -> String {
    "axis".to_string()
}

fn default_overlay_grid_enabled() -> bool {
    true
}

fn default_overlay_grid_density() -> u32 {
    3
}

fn default_overlay_horizon_enabled() -> bool {
    true
}

impl Default for EditorOverlayPrefsV1 {
    fn default() -> Self {
        Self {
            grid_enabled: default_overlay_grid_enabled(),
            grid_density: default_overlay_grid_density(),
            horizon_enabled: default_overlay_horizon_enabled(),
            seam_overlay_enabled: false,
            seam_overlay_mode: default_seam_overlay_mode(),
            mask_overlay_enabled: false,
            exposure_overlay_enabled: false,
            exposure_overlay_mode: default_exposure_overlay_mode(),
            ghost_overlay_enabled: false,
            cost_overlay_enabled: false,
            parallax_overlay_enabled: false,
            parallax_overlay_mode: default_parallax_overlay_mode(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EditorUiStateV1 {
    #[serde(default)]
    pub overlays: EditorOverlayPrefsV1,
    #[serde(default)]
    pub detail_viewer: DetailViewerStateV1,
    #[serde(default)]
    pub post_process: EditorPostProcessStateV1,
    /// Offline-first collaborative annotations. UI-only unless explicitly exported.
    #[serde(default)]
    pub annotations: crate::annotations::AnnotationDocumentV1,

    /// UI convenience: stash per-mode editor state so mode switches are reversible.
    ///
    /// These do not affect renders directly; the active editor state remains `project.editor`.
    #[serde(default)]
    pub editor_backup_panorama: Option<aurastitch_core::panorama::EditorState>,
    #[serde(default)]
    pub editor_backup_planar: Option<aurastitch_core::panorama::EditorState>,
}
