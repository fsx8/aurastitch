use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CameraPoseManifestV1 {
    pub rotation: [[f64; 3]; 3],
    pub focal_length_px: f64,
    #[serde(default)]
    pub translation: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CropRectManifestV1 {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditorManifestV1 {
    pub projection: String,
    pub global_yaw_deg: f64,
    pub global_pitch_deg: f64,
    pub global_roll_deg: f64,
    #[serde(default)]
    pub base_output_width: Option<u32>,
    #[serde(default)]
    pub base_output_height: Option<u32>,
    #[serde(default)]
    pub crop_rect: Option<CropRectManifestV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LayerEntryV1 {
    pub image_id: u32,

    /// Stable identifier for matching this layer back to the source project image.
    ///
    /// This must remain stable across image reorder/renumber operations.
    ///
    /// When present, reimport should prefer this over `image_id`.
    #[serde(default)]
    pub image_stable_id: Option<String>,
    pub source_path: String,
    #[serde(default)]
    pub lens_group_id: Option<String>,
    pub gain_rgb: [f32; 3],
    pub rgb: String,
    pub alpha: String,

    /// Deterministic pixel hash of the exported RGB/alpha assets.
    ///
    /// These are used for round-trip reimport detection and are intended to be stable even if the
    /// underlying file encoding changes (e.g. metadata/compression) without changing pixels.
    #[serde(default)]
    pub rgb_pixel_hash: Option<String>,
    #[serde(default)]
    pub alpha_pixel_hash: Option<String>,
    #[serde(default)]
    pub pixel_hash_alg: Option<String>,
    #[serde(default)]
    pub rgb_pixel_format: Option<String>,
    #[serde(default)]
    pub alpha_pixel_format: Option<String>,
    #[serde(default)]
    pub rgb_width: Option<u32>,
    #[serde(default)]
    pub rgb_height: Option<u32>,

    pub camera: CameraPoseManifestV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PatchEntryV1 {
    pub patch_id: String,
    pub name: String,
    pub rgb: String,
    pub alpha: String,

    #[serde(default)]
    pub rgb_pixel_hash: Option<String>,
    #[serde(default)]
    pub alpha_pixel_hash: Option<String>,
    #[serde(default)]
    pub pixel_hash_alg: Option<String>,
    #[serde(default)]
    pub rgb_pixel_format: Option<String>,
    #[serde(default)]
    pub alpha_pixel_format: Option<String>,
    #[serde(default)]
    pub rgb_width: Option<u32>,
    #[serde(default)]
    pub rgb_height: Option<u32>,
}

/// One blend-plane layer entry: a per-exposure-group blended panorama emitted
/// as a named layer of the layers bundle.
///
/// Unlike [`LayerEntryV1`] (a warped per-source contribution with a camera
/// pose) a blend plane is a full-canvas blended panorama, so it carries no
/// camera and no gain — downstream consumers treat it as a reference/output
/// layer, not a relightable source layer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BlendPlaneEntryV1 {
    /// Layer name: "Exposure 1", "Exposure 2 (HDR)". Produced by
    /// [`blend_plane_layer_name`].
    pub name: String,
    /// Zero-based plane index in exposure-level order (darkest first — the
    /// same order as the `_exposure_<n>.tif` standalone plane files).
    pub plane_index: u32,
    /// False for LDR planes ("Exposure N"). True is reserved for the
    /// HDR per-group planes ("Exposure N (HDR)"), which are not emitted
    /// yet.
    pub hdr: bool,
    /// Project image ids of the exposure group behind this plane (same id
    /// domain as [`LayerEntryV1::image_id`]; ascending in group order).
    pub source_image_ids: Vec<u32>,
    pub rgb: String,
    pub alpha: String,

    /// Deterministic pixel hash of the exported assets (same algorithm and
    /// semantics as the per-layer hashes).
    #[serde(default)]
    pub rgb_pixel_hash: Option<String>,
    #[serde(default)]
    pub alpha_pixel_hash: Option<String>,
    #[serde(default)]
    pub pixel_hash_alg: Option<String>,
    #[serde(default)]
    pub rgb_pixel_format: Option<String>,
    #[serde(default)]
    pub alpha_pixel_format: Option<String>,
    #[serde(default)]
    pub rgb_width: Option<u32>,
    #[serde(default)]
    pub rgb_height: Option<u32>,
}

/// Layer names of blend planes; numbered from 1, darkest exposure first.
pub fn blend_plane_layer_name(plane_index: u32, hdr: bool) -> String {
    if hdr {
        format!("Exposure {} (HDR)", plane_index + 1)
    } else {
        format!("Exposure {}", plane_index + 1)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MaskEntryV1 {
    pub image_id: u32,

    /// Stable identifier for matching this mask back to the source project image.
    /// When present, reimport should prefer this over `image_id`.
    #[serde(default)]
    pub image_stable_id: Option<String>,
    pub path: String,
    #[serde(default)]
    pub mask_hash: Option<String>,
    #[serde(default)]
    pub mask_hash_alg: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LayersManifestV1 {
    pub version: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub downscale: u32,
    pub format: String,
    pub layers_mode: String,

    /// Photometric intent for downstream editor assembly.
    #[serde(default)]
    pub seam: Option<String>,
    #[serde(default)]
    pub seam_mode: Option<String>,
    #[serde(default)]
    pub blend: Option<String>,
    #[serde(default)]
    pub multiband_levels: Option<u32>,
    #[serde(default)]
    pub feather_radius: u16,
    #[serde(default)]
    pub seam_mincut_band: u32,
    /// Negative log2 downscale of the seam solve (see
    /// `PhotometricSettingsV1::seam_precision`). `<= 0`.
    #[serde(default)]
    pub seam_precision: i32,
    /// Initial labeling of the optimum seam solver (see
    /// `PhotometricSettingsV1::seam_init`).
    #[serde(default)]
    pub seam_init: aurastitch_core::seam::SeamInit,
    #[serde(default)]
    pub exposure_fusion: bool,
    #[serde(default)]
    pub zero_overlap: Option<bool>,
    #[serde(default)]
    pub mask_behavior: Option<String>,

    pub color_working: String,
    pub color_output: String,
    pub input_assume: String,

    pub viewpoint_plane_axis: String,
    pub localwarp_enabled: bool,
    pub editor: EditorManifestV1,

    pub layers: Vec<LayerEntryV1>,
    #[serde(default)]
    pub patches: Vec<PatchEntryV1>,

    /// Optional blend-plane layers. Absent when the export carried no planes so
    /// default/legacy manifests stay byte-identical.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blend_planes: Vec<BlendPlaneEntryV1>,

    /// Optional user-provided masks copied into the export.
    #[serde(default)]
    pub masks: Vec<MaskEntryV1>,

    /// File name of the layered Photoshop document (`layers.psd` /
    /// `layers.psb`) holding every layer, when one was written. Omitted
    /// otherwise, so default manifests stay byte-identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layered_psd: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_serializes_with_required_fields() {
        let m = LayersManifestV1 {
            layered_psd: None,
            version: 1,
            output_width: 100,
            output_height: 50,
            downscale: 2,
            format: "tiff16".to_string(),
            layers_mode: "rgb+alpha".to_string(),
            seam: Some("on".to_string()),
            seam_mode: Some("graphcut".to_string()),
            blend: Some("multiband".to_string()),
            multiband_levels: Some(6),
            feather_radius: 2,
            seam_mincut_band: 8,
            seam_precision: 0,
            seam_init: aurastitch_core::seam::SeamInit::Greedy,
            exposure_fusion: true,
            zero_overlap: Some(false),
            mask_behavior: Some("transparent".to_string()),
            color_working: "linear-srgb".to_string(),
            color_output: "srgb".to_string(),
            input_assume: "srgb".to_string(),
            viewpoint_plane_axis: "z".to_string(),
            localwarp_enabled: false,
            editor: EditorManifestV1 {
                projection: "spherical".to_string(),
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                base_output_width: Some(200),
                base_output_height: Some(100),
                crop_rect: Some(CropRectManifestV1 {
                    x: 1,
                    y: 2,
                    width: 3,
                    height: 4,
                }),
            },
            layers: vec![LayerEntryV1 {
                image_id: 0,
                image_stable_id: Some("sha256-first-1mb:deadbeef".to_string()),
                source_path: "a.png".to_string(),
                lens_group_id: None,
                gain_rgb: [1.0, 1.0, 1.0],
                rgb: "layer_000_rgb.tif".to_string(),
                alpha: "layer_000_alpha.tif".to_string(),
                rgb_pixel_hash: Some("deadbeef".to_string()),
                alpha_pixel_hash: Some("deadbeef".to_string()),
                pixel_hash_alg: Some("sha256-raw-pixels-v1".to_string()),
                rgb_pixel_format: Some("rgb16".to_string()),
                alpha_pixel_format: Some("gray16".to_string()),
                rgb_width: Some(100),
                rgb_height: Some(50),
                camera: CameraPoseManifestV1 {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 100.0,
                    translation: None,
                },
            }],
            patches: vec![],
            blend_planes: vec![],
            masks: vec![],
        };

        let s = serde_json::to_string_pretty(&m).unwrap();
        assert!(s.contains("\"output_width\""));
        assert!(s.contains("\"viewpoint_plane_axis\""));
        assert!(s.contains("\"localwarp_enabled\""));
        assert!(s.contains("\"camera\""));
        // Skip-at-default: an empty plane list must not appear in the JSON
        // (default/legacy manifests stay byte-identical).
        assert!(!s.contains("blend_planes"), "{s}");
    }

    #[test]
    fn blend_plane_layer_names_follow_the_templates() {
        // The number is the zero-based plane index.
        assert_eq!(blend_plane_layer_name(0, false), "Exposure 1");
        assert_eq!(blend_plane_layer_name(3, false), "Exposure 4");
        assert_eq!(blend_plane_layer_name(0, true), "Exposure 1 (HDR)");
        assert_eq!(blend_plane_layer_name(7, true), "Exposure 8 (HDR)");
    }

    #[test]
    fn blend_plane_entries_roundtrip_and_skip_when_absent() {
        let base = || LayersManifestV1 {
            layered_psd: None,
            version: 1,
            output_width: 10,
            output_height: 10,
            downscale: 1,
            format: "tiff16".to_string(),
            layers_mode: "rgba".to_string(),
            seam: None,
            seam_mode: None,
            blend: None,
            multiband_levels: None,
            feather_radius: 0,
            seam_mincut_band: 0,
            seam_precision: 0,
            seam_init: aurastitch_core::seam::SeamInit::Greedy,
            exposure_fusion: false,
            zero_overlap: None,
            mask_behavior: None,
            color_working: "linear-srgb".to_string(),
            color_output: "srgb".to_string(),
            input_assume: "srgb".to_string(),
            viewpoint_plane_axis: "z".to_string(),
            localwarp_enabled: false,
            editor: EditorManifestV1 {
                projection: "spherical".to_string(),
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                base_output_width: None,
                base_output_height: None,
                crop_rect: None,
            },
            layers: vec![],
            patches: vec![],
            blend_planes: vec![],
            masks: vec![],
        };

        // Without planes the key is absent (default-off byte identity).
        let without = serde_json::to_string(&base()).unwrap();
        assert!(!without.contains("blend_planes"), "{without}");

        // With planes the entry round-trips deterministically.
        let mut with = base();
        with.blend_planes.push(BlendPlaneEntryV1 {
            name: blend_plane_layer_name(0, false),
            plane_index: 0,
            hdr: false,
            source_image_ids: vec![0, 1],
            rgb: "blend_plane_000.tif".to_string(),
            alpha: "blend_plane_000.tif".to_string(),
            rgb_pixel_hash: Some("deadbeef".to_string()),
            alpha_pixel_hash: Some("deadbeef".to_string()),
            pixel_hash_alg: Some("sha256-raw-pixels-v1".to_string()),
            rgb_pixel_format: Some("rgba8".to_string()),
            alpha_pixel_format: Some("rgba8".to_string()),
            rgb_width: Some(10),
            rgb_height: Some(10),
        });
        let json = serde_json::to_string_pretty(&with).unwrap();
        assert!(json.contains("\"blend_planes\""), "{json}");
        assert!(json.contains("\"Exposure 1\""), "{json}");
        let parsed: LayersManifestV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, with);
    }

    #[test]
    fn layer_filenames_are_deterministic() {
        for idx in 0..5usize {
            let base = format!("layer_{idx:03}");
            assert_eq!(base, format!("layer_{:03}", idx));
        }
    }
}
