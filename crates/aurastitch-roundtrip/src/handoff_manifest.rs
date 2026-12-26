use serde::{Deserialize, Serialize};

use crate::layers_manifest;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExportHandoffOutputV1 {
    /// Output path as written by the export command.
    pub path: String,
    pub format: String,
    pub width: u32,
    pub height: u32,

    /// Pixel hash of the exported content (raw pixels, not file bytes).
    pub pixel_hash: String,
    pub pixel_hash_alg: String,
    pub pixel_format: String,

    /// Output encoding for downstream tools: "srgb" or "linear".
    pub encoding: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExportHandoffManifestV1 {
    pub version: u32,
    pub project: String,
    pub exported_at_unix: i64,

    /// Editor transform required for pixel-space alignment.
    pub editor: layers_manifest::EditorManifestV1,

    pub output: ExportHandoffOutputV1,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_roundtrips_json() {
        let m = ExportHandoffManifestV1 {
            version: 1,
            project: "project.json".to_string(),
            exported_at_unix: 123,
            editor: layers_manifest::EditorManifestV1 {
                projection: "spherical".to_string(),
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                base_output_width: Some(2),
                base_output_height: Some(1),
                crop_rect: None,
            },
            output: ExportHandoffOutputV1 {
                path: "out.dng".to_string(),
                format: "dng".to_string(),
                width: 2,
                height: 1,
                pixel_hash: "deadbeef".to_string(),
                pixel_hash_alg: "sha256-raw-pixels-v1".to_string(),
                pixel_format: "rgbf32".to_string(),
                encoding: "linear".to_string(),
            },
        };
        let s = serde_json::to_string_pretty(&m).unwrap();
        let rt: ExportHandoffManifestV1 = serde_json::from_str(&s).unwrap();
        assert_eq!(rt, m);
    }
}
