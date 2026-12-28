use std::path::Path;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::{project_fs, PanobellaProjectV1, TemplateSettingsV1};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecipeV1 {
    pub version: u32,
    pub app_version_min: String,
    /// Stable identifier for built-in recipes.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub created_at: String,
    /// Markdown explanation shown in-app / CLI.
    pub explanation_md: String,
    pub settings: TemplateSettingsV1,
}

impl RecipeV1 {
    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("read recipe {}", path.display()))?;
        let v: serde_json::Value = serde_json::from_slice(&bytes)
            .with_context(|| format!("parse recipe {}", path.display()))?;
        let ver = v.get("version").and_then(|x| x.as_u64()).unwrap_or(0);
        match ver {
            1 => {
                let r: RecipeV1 = serde_json::from_value(v)
                    .with_context(|| format!("parse recipe v1 {}", path.display()))?;
                Ok(r)
            }
            other => anyhow::bail!("unsupported recipe version {other}"),
        }
    }

    pub fn save_json(&self, path: &Path) -> anyhow::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).context("serialize recipe")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        std::fs::write(path, bytes).with_context(|| format!("write recipe {}", path.display()))?;
        Ok(())
    }

    pub fn apply_to_project(&self, p: &mut PanobellaProjectV1) {
        self.settings.apply_to_project(p);
    }

    pub fn diff_summary_paths(
        before: &PanobellaProjectV1,
        after: &PanobellaProjectV1,
    ) -> anyhow::Result<Vec<String>> {
        let mut b = before.clone();
        b.normalize_for_save();
        let mut a = after.clone();
        a.normalize_for_save();

        let before_bytes = serde_json::to_vec_pretty(&b).context("serialize before project")?;
        let after_bytes = serde_json::to_vec_pretty(&a).context("serialize after project")?;
        Ok(project_fs::summarize_changed_fields_json(
            &before_bytes,
            &after_bytes,
        ))
    }

    pub fn diff_summary_paths_for_apply(
        &self,
        before: &PanobellaProjectV1,
    ) -> anyhow::Result<Vec<String>> {
        let mut after = before.clone();
        self.apply_to_project(&mut after);
        Self::diff_summary_paths(before, &after)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinRecipeKind {
    FastPreview,
    MaskAndSeamDebug,
    TutorialDeterministic,
}

pub fn builtin_recipes() -> Vec<RecipeV1> {
    // Built-in recipe exports should be stable across runs.
    // (User-created recipes can set their own timestamps.)
    let created_at = "2026-02-01T00:00:00Z".to_string();

    let mut fast = TemplateSettingsV1 {
        photometric: crate::PhotometricSettingsV1::default(),
        output: crate::OutputSettingsV1::default(),
        color_management: crate::ColorManagementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        stitch_mode: Default::default(),
        planar: Default::default(),
        optimize: None,
        sequence: None,
        control_point_assistant: Default::default(),
        lens_groups: Vec::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        response_curve_behavior: Default::default(),
        image_camera_overrides: std::collections::BTreeMap::new(),
        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        rig: None,
        stereo: None,
    };
    fast.photometric.seam = "off".to_string();
    // The project schema uses "feather"|"multiband". Treat feather as the linear blend mode.
    fast.photometric.blend = "feather".to_string();
    fast.photometric.localwarp = "off".to_string();
    fast.photometric.deghost = "off".to_string();
    fast.photometric.hole_fill = "off".to_string();
    fast.editor.output_width = 1024;
    fast.editor.output_height = 512;

    let mut mask_dbg = fast.clone();
    mask_dbg.photometric.seam = "on".to_string();
    mask_dbg.photometric.seam_mode = "simple".to_string();
    mask_dbg.photometric.mask_behavior = "seam_only".to_string();
    mask_dbg.photometric.seam_levels = 1;
    mask_dbg.photometric.blend = "feather".to_string();

    let mut tut = fast.clone();
    // Small, deterministic output size for tutorial smoke checks.
    tut.editor.output_width = 192;
    tut.editor.output_height = 96;

    vec![
        RecipeV1 {
            version: 1,
            app_version_min: "0.1.0".to_string(),
            id: "fast_preview".to_string(),
            name: "Fast preview".to_string(),
            description: Some("Speed-first settings for quick iteration".to_string()),
            created_at: created_at.clone(),
            explanation_md: "Turns off seam finding and heavy post steps, uses feather (linear) blending, and caps output size for speed. Reversible via Undo (in-app) or by restoring the backup file (CLI).".to_string(),
            settings: fast,
        },
        RecipeV1 {
            version: 1,
            app_version_min: "0.1.0".to_string(),
            id: "mask_and_seam_debug".to_string(),
            name: "Mask + seam debug".to_string(),
            description: Some("Make masks strongly influence seam placement".to_string()),
            created_at: created_at.clone(),
            explanation_md: "Enables seam finding and sets seam mode + mask behavior to respect masks (R=exclude, G=prefer). Useful when you are painting masks and want the seam to follow them.".to_string(),
            settings: mask_dbg,
        },
        RecipeV1 {
            version: 1,
            app_version_min: "0.1.0".to_string(),
            id: "tutorial_deterministic".to_string(),
            name: "Tutorial (deterministic)".to_string(),
            description: Some("Tiny output + deterministic settings used by the offline tutorial".to_string()),
            created_at,
            explanation_md: "This recipe is used by the offline tutorial dataset. It keeps output size small and disables nondeterministic/heavy steps so the tutorial can be smoke-tested with a stable checksum.".to_string(),
            settings: tut,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_roundtrip_json() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("recipe.json");
        let r = builtin_recipes()
            .into_iter()
            .find(|r| r.id == "fast_preview")
            .unwrap();
        r.save_json(&path).unwrap();
        let loaded = RecipeV1::load_json(&path).unwrap();
        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.id, "fast_preview");
        assert_eq!(loaded.settings.photometric.seam, "off");
    }

    #[test]
    fn recipe_apply_changes_expected_fields() {
        let r = builtin_recipes()
            .into_iter()
            .find(|r| r.id == "fast_preview")
            .unwrap();
        let mut p = crate::fixture_project(Vec::new());
        p.photometric.seam = "on".to_string();

        let before = p.clone();
        r.apply_to_project(&mut p);
        assert_eq!(p.photometric.seam, "off");

        let diff = RecipeV1::diff_summary_paths(&before, &p).unwrap();
        assert!(
            diff.iter().any(|s| s.contains("photometric")),
            "diff={diff:?}"
        );
    }
}
