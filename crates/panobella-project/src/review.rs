use crate::append::json_eq;
use serde::{Deserialize, Serialize};

use crate::{EditorOverlayPrefsV1, ProjectMetadataV1};

/// Review package settings payload.
///
/// This is intentionally limited-scope and versioned: importing settings must never
/// silently change rendered output. Pixel-affecting settings (e.g. `editor`) require explicit
/// opt-in during merge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewSettingsV1 {
    pub version: u32, // = 1

    /// Pixel-affecting editor settings. Import is opt-in.
    #[serde(default)]
    pub editor: Option<panobella_core::panorama::EditorState>,

    /// Non-pixel metadata (GPS/heading/orientation). Safe to merge.
    #[serde(default)]
    pub metadata: Option<ProjectMetadataV1>,

    /// UI-only overlay preferences. Safe to merge.
    #[serde(default)]
    pub overlays: Option<EditorOverlayPrefsV1>,
}

impl Default for ReviewSettingsV1 {
    fn default() -> Self {
        Self {
            version: 1,
            editor: None,
            metadata: None,
            overlays: None,
        }
    }
}

pub use crate::append::SettingsConflictStrategy;

#[derive(Debug, Clone)]
pub struct ReviewSettingsMergeOptions {
    pub apply_editor: bool,
    pub apply_metadata: bool,
    pub apply_overlays: bool,
    pub on_conflict: SettingsConflictStrategy,
}

impl Default for ReviewSettingsMergeOptions {
    fn default() -> Self {
        Self {
            apply_editor: false,
            apply_metadata: true,
            apply_overlays: false,
            on_conflict: SettingsConflictStrategy::Fail,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettingsConflictV1 {
    pub field: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ReviewSettingsMergeReportV1 {
    pub applied_fields: Vec<String>,
    /// Fields present in the incoming settings but not applied due to merge options.
    pub skipped_fields: Vec<String>,
    pub conflicts: Vec<SettingsConflictV1>,
}

impl ReviewSettingsV1 {
    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.version != 1 {
            anyhow::bail!(
                "unsupported review settings version {} (supports v1)",
                self.version
            );
        }
        Ok(())
    }
}

pub fn merge_review_settings_into_project(
    project: &mut crate::PanobellaProjectV1,
    incoming: &ReviewSettingsV1,
    opts: &ReviewSettingsMergeOptions,
) -> anyhow::Result<ReviewSettingsMergeReportV1> {
    incoming.validate_basic()?;

    let mut rep = ReviewSettingsMergeReportV1::default();

    // editor (pixel-affecting): require opt-in.
    if let Some(ed) = incoming.editor.as_ref() {
        if opts.apply_editor {
            // EditorState does not guarantee PartialEq; compare canonical JSON instead.
            if !json_eq(&project.editor, ed) {
                project.editor = ed.clone();
                rep.applied_fields.push("editor".to_string());
            }
        } else if !json_eq(&project.editor, ed) {
            rep.skipped_fields.push("editor".to_string());
        }
    }

    // overlays (UI-only): opt-in by default.
    if let Some(ov) = incoming.overlays.as_ref() {
        if opts.apply_overlays {
            if project.editor_ui.overlays != *ov {
                project.editor_ui.overlays = ov.clone();
                rep.applied_fields.push("editor_ui.overlays".to_string());
            }
        } else if project.editor_ui.overlays != *ov {
            rep.skipped_fields.push("editor_ui.overlays".to_string());
        }
    }

    // metadata: merge field-by-field.
    if let Some(meta) = incoming.metadata.as_ref() {
        if opts.apply_metadata {
            merge_metadata(&mut project.metadata, meta, opts.on_conflict, &mut rep);
        } else if project.metadata != *meta {
            rep.skipped_fields.push("metadata".to_string());
        }
    }

    Ok(rep)
}

fn merge_metadata(
    local: &mut ProjectMetadataV1,
    incoming: &ProjectMetadataV1,
    on_conflict: SettingsConflictStrategy,
    rep: &mut ReviewSettingsMergeReportV1,
) {
    fn set_opt<T: Clone + PartialEq>(
        local: &mut Option<T>,
        incoming: &Option<T>,
        field: &str,
        on_conflict: SettingsConflictStrategy,
        rep: &mut ReviewSettingsMergeReportV1,
    ) {
        match (local.as_ref(), incoming.as_ref()) {
            (_, None) => {}
            (None, Some(v)) => {
                *local = Some(v.clone());
                rep.applied_fields.push(field.to_string());
            }
            (Some(lv), Some(iv)) => {
                if lv == iv {
                    return;
                }
                match on_conflict {
                    SettingsConflictStrategy::Fail => rep.conflicts.push(SettingsConflictV1 {
                        field: field.to_string(),
                        reason: "conflicting values".to_string(),
                    }),
                    SettingsConflictStrategy::KeepLocal => rep.conflicts.push(SettingsConflictV1 {
                        field: field.to_string(),
                        reason: "conflict (kept local)".to_string(),
                    }),
                    SettingsConflictStrategy::TakeIncoming => {
                        *local = Some(iv.clone());
                        rep.applied_fields.push(field.to_string());
                    }
                }
            }
        }
    }

    set_opt(
        &mut local.gps,
        &incoming.gps,
        "metadata.gps",
        on_conflict,
        rep,
    );
    set_opt(
        &mut local.heading_deg,
        &incoming.heading_deg,
        "metadata.heading_deg",
        on_conflict,
        rep,
    );
    set_opt(
        &mut local.pitch_deg,
        &incoming.pitch_deg,
        "metadata.pitch_deg",
        on_conflict,
        rep,
    );
    set_opt(
        &mut local.roll_deg,
        &incoming.roll_deg,
        "metadata.roll_deg",
        on_conflict,
        rep,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_project() -> crate::PanobellaProjectV1 {
        crate::PanobellaProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: Vec::new(),
            lens_groups: Vec::new(),
            lens_group_camera_overrides: std::collections::BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: std::collections::BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: std::collections::BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: crate::PhotometricSettingsV1::default(),
            output: crate::OutputSettingsV1::default(),
            color_management: crate::ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::MetadataPlacementSettingsV1::default(),
            editor: panobella_core::panorama::EditorState {
                output_width: 2,
                output_height: 2,
                ..Default::default()
            },
            parallax: Default::default(),
            editor_ui: crate::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        }
    }

    #[test]
    fn review_settings_roundtrip_json() {
        let s = ReviewSettingsV1 {
            version: 1,
            editor: None,
            metadata: Some(ProjectMetadataV1 {
                gps: None,
                heading_deg: Some(12.0),
                pitch_deg: None,
                roll_deg: None,
                ..Default::default()
            }),
            overlays: Some(EditorOverlayPrefsV1::default()),
        };
        let json = serde_json::to_string_pretty(&s).unwrap();
        let s2: ReviewSettingsV1 = serde_json::from_str(&json).unwrap();
        assert!(json_eq(&s, &s2));
    }

    #[test]
    fn merge_metadata_additive_by_default() {
        let mut project = minimal_project();
        let incoming = ReviewSettingsV1 {
            version: 1,
            editor: None,
            metadata: Some(ProjectMetadataV1 {
                gps: None,
                heading_deg: Some(33.0),
                pitch_deg: None,
                roll_deg: None,
                ..Default::default()
            }),
            overlays: None,
        };
        let rep = merge_review_settings_into_project(&mut project, &incoming, &Default::default())
            .unwrap();
        assert!(rep.conflicts.is_empty());
        assert_eq!(project.metadata.heading_deg, Some(33.0));
        assert!(rep
            .applied_fields
            .contains(&"metadata.heading_deg".to_string()));
    }

    #[test]
    fn merge_editor_requires_opt_in() {
        let mut project = minimal_project();
        let mut ed = project.editor.clone();
        ed.global_yaw_deg = 10.0;
        let incoming = ReviewSettingsV1 {
            version: 1,
            editor: Some(ed.clone()),
            metadata: None,
            overlays: None,
        };

        let rep = merge_review_settings_into_project(&mut project, &incoming, &Default::default())
            .unwrap();
        assert!(rep.conflicts.is_empty());
        assert!(rep.skipped_fields.contains(&"editor".to_string()));
        assert_ne!(project.editor.global_yaw_deg, 10.0);

        let opts = ReviewSettingsMergeOptions {
            apply_editor: true,
            ..Default::default()
        };
        let rep2 = merge_review_settings_into_project(&mut project, &incoming, &opts).unwrap();
        assert!(rep2.conflicts.is_empty());
        assert_eq!(project.editor.global_yaw_deg, 10.0);
    }
}
