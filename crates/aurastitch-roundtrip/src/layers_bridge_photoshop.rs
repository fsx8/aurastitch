use std::path::{Path, PathBuf};

use anyhow::Context as _;
use aurastitch_core::input_guard::{read_regular_file_up_to, MAX_DOCUMENT_BYTES};

use crate::layers_manifest;
use crate::manifest_paths::check_relative;

pub fn read_layers_manifest(dir: &Path) -> anyhow::Result<layers_manifest::LayersManifestV1> {
    let path = dir.join("manifest.json");
    let bytes = read_regular_file_up_to(&path, MAX_DOCUMENT_BYTES)
        .with_context(|| format!("read {}", path.display()))?;
    let m: layers_manifest::LayersManifestV1 =
        serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
    if m.version != 1 {
        anyhow::bail!("unsupported layers manifest version {}", m.version);
    }
    Ok(m)
}

/// The script that opens every exported file as a layer of one document. It
/// opens the files next to itself, so a manifest that names files elsewhere is
/// an error.
pub fn photoshop_bridge_jsx_v1(
    manifest: &layers_manifest::LayersManifestV1,
) -> anyhow::Result<String> {
    let mut s = String::new();
    s.push_str("// AuraStitch Photoshop bridge (manifest v1)\n");
    s.push_str("// Generated deterministically from manifest.json.\n");
    s.push_str("// Limitations:\n");
    s.push_str("// - Best with export-layers --format png --layers-mode rgba\n");
    s.push_str("// - Separate alpha files are not currently imported as layer masks\n\n");
    s.push_str("#target photoshop\n");
    s.push_str("app.displayDialogs = DialogModes.NO;\n");
    s.push_str("var base = File($.fileName).parent;\n");
    s.push_str(&format!(
        "var doc = app.documents.add({}, {}, 72, \"AuraStitch Layers\", NewDocumentMode.RGB, DocumentFill.TRANSPARENT);\n",
        manifest.output_width, manifest.output_height
    ));
    s.push_str("function importLayer(relPath, name) {\n");
    s.push_str("  var f = File(base + \"/\" + relPath);\n");
    s.push_str("  if (!f.exists) { throw new Error('Missing file: ' + relPath); }\n");
    s.push_str("  var tmp = app.open(f);\n");
    s.push_str("  tmp.activeLayer.name = name;\n");
    s.push_str("  tmp.activeLayer.duplicate(doc, ElementPlacement.PLACEATBEGINNING);\n");
    s.push_str("  tmp.close(SaveOptions.DONOTSAVECHANGES);\n");
    s.push_str("}\n\n");

    for l in &manifest.layers {
        // Prefer importing the RGB file; for png/rgba mode this includes alpha.
        let name = format!("img {}", l.image_id);
        s.push_str(&format!(
            "importLayer('{}', '{}');\n",
            jsx_path(&l.rgb)?,
            escape_jsx_string(&name)
        ));
    }
    if !manifest.patches.is_empty() {
        s.push_str("\n// Patches\n");
        for p in &manifest.patches {
            let name = format!("patch {}", p.name);
            s.push_str(&format!(
                "importLayer('{}', '{}');\n",
                jsx_path(&p.rgb)?,
                escape_jsx_string(&name)
            ));
        }
    }
    if !manifest.blend_planes.is_empty() {
        // Blend planes: imported with their layer names ("Exposure 1" /
        // "Exposure 1 (HDR)").
        s.push_str("\n// Blend planes\n");
        for p in &manifest.blend_planes {
            s.push_str(&format!(
                "importLayer('{}', '{}');\n",
                jsx_path(&p.rgb)?,
                escape_jsx_string(&p.name)
            ));
        }
    }
    Ok(s)
}

fn escape_jsx_string(s: &str) -> String {
    // A string literal ends at its quote and may not hold a line break, which
    // for ExtendScript includes U+2028 and U+2029.
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' | '"' | '\'' => out.extend(['\\', c]),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                out.push_str(&format!("\\u{:04x}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out
}

fn jsx_path(p: &str) -> anyhow::Result<String> {
    check_relative(p)?;
    // `File` takes a URI: forward slashes on every platform, and a percent
    // sign would start an escape.
    let uri = p.replace('\\', "/").replace('%', "%25");
    Ok(escape_jsx_string(&uri))
}

pub fn default_bridge_out_path(layers_dir: &Path) -> PathBuf {
    layers_dir.join("photoshop_import.jsx")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsx_contains_layer_paths() {
        let m = layers_manifest::LayersManifestV1 {
            layered_psd: None,
            version: 1,
            output_width: 100,
            output_height: 50,
            downscale: 1,
            format: "png".to_string(),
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
            editor: layers_manifest::EditorManifestV1 {
                projection: "spherical".to_string(),
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                base_output_width: Some(100),
                base_output_height: Some(50),
                crop_rect: None,
            },
            layers: vec![layers_manifest::LayerEntryV1 {
                image_id: 0,
                image_stable_id: None,
                source_path: "a.png".to_string(),
                lens_group_id: None,
                gain_rgb: [1.0, 1.0, 1.0],
                rgb: "layer_000.png".to_string(),
                alpha: "layer_000.png".to_string(),
                rgb_pixel_hash: None,
                alpha_pixel_hash: None,
                pixel_hash_alg: None,
                rgb_pixel_format: None,
                alpha_pixel_format: None,
                rgb_width: None,
                rgb_height: None,
                camera: layers_manifest::CameraPoseManifestV1 {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 1.0,
                    translation: None,
                },
            }],
            patches: vec![],
            blend_planes: vec![],
            masks: vec![],
        };
        let jsx = photoshop_bridge_jsx_v1(&m).unwrap();
        assert!(jsx.contains("layer_000.png"));
        assert!(jsx.contains("AuraStitch Layers"));
    }

    #[test]
    fn jsx_escapes_single_quotes_and_newlines() {
        let m = layers_manifest::LayersManifestV1 {
            layered_psd: None,
            version: 1,
            output_width: 10,
            output_height: 10,
            downscale: 1,
            format: "png".to_string(),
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
            editor: layers_manifest::EditorManifestV1 {
                projection: "spherical".to_string(),
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                base_output_width: Some(10),
                base_output_height: Some(10),
                crop_rect: None,
            },
            layers: vec![layers_manifest::LayerEntryV1 {
                image_id: 0,
                image_stable_id: None,
                source_path: "a.png".to_string(),
                lens_group_id: None,
                gain_rgb: [1.0, 1.0, 1.0],
                rgb: "layer_0'0\n.png".to_string(),
                alpha: "layer_0'0\n.png".to_string(),
                rgb_pixel_hash: None,
                alpha_pixel_hash: None,
                pixel_hash_alg: None,
                rgb_pixel_format: None,
                alpha_pixel_format: None,
                rgb_width: None,
                rgb_height: None,
                camera: layers_manifest::CameraPoseManifestV1 {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 1.0,
                    translation: None,
                },
            }],
            patches: vec![],
            blend_planes: vec![],
            masks: vec![],
        };
        let jsx = photoshop_bridge_jsx_v1(&m).unwrap();
        assert!(jsx.contains("layer_0\\'0\\n.png"), "{jsx}");

        // Every other line break and control character, and a file elsewhere.
        let mut m = m;
        m.layers[0].rgb = "a\u{2028}b\u{2029}c\u{85}d\0%2e.png".to_string();
        let jsx = photoshop_bridge_jsx_v1(&m).unwrap();
        assert!(
            jsx.contains("'a\\u2028b\\u2029c\\u0085d\\u0000%252e.png'"),
            "{jsx}"
        );
        m.layers[0].rgb = "../a.png".to_string();
        assert!(photoshop_bridge_jsx_v1(&m).is_err());
    }

    #[test]
    fn jsx_imports_blend_planes_by_name() {
        let m = layers_manifest::LayersManifestV1 {
            layered_psd: None,
            version: 1,
            output_width: 10,
            output_height: 10,
            downscale: 1,
            format: "png".to_string(),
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
            editor: layers_manifest::EditorManifestV1 {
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
            blend_planes: vec![layers_manifest::BlendPlaneEntryV1 {
                name: layers_manifest::blend_plane_layer_name(0, false),
                plane_index: 0,
                hdr: false,
                source_image_ids: vec![0],
                rgb: "blend_plane_000.tif".to_string(),
                alpha: "blend_plane_000.tif".to_string(),
                rgb_pixel_hash: None,
                alpha_pixel_hash: None,
                pixel_hash_alg: None,
                rgb_pixel_format: None,
                alpha_pixel_format: None,
                rgb_width: None,
                rgb_height: None,
            }],
            masks: vec![],
        };
        let jsx = photoshop_bridge_jsx_v1(&m).unwrap();
        assert!(
            jsx.contains("importLayer('blend_plane_000.tif', 'Exposure 1');"),
            "{jsx}"
        );
        assert!(jsx.contains("// Blend planes"), "{jsx}");

        // No planes -> no plane section (deterministic default-off shape).
        let mut no_planes = m;
        no_planes.blend_planes.clear();
        let jsx = photoshop_bridge_jsx_v1(&no_planes).unwrap();
        assert!(!jsx.contains("// Blend planes"), "{jsx}");
    }
}
