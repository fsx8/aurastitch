//! The automatic framing: which view and crop show an aligned set.

use aurastitch_core::panorama::{covered_crop, EditorState, OptimalOutput};
use aurastitch_core::types::CameraPose;
use aurastitch_core::Projection;
use serde::Deserialize;
use std::path::Path;

/// What `editor_reframe` sets back to automatic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FramePart {
    /// The projection, its canvas and where it points.
    Projection,
    /// Tilt and roll.
    Horizon,
    Crop,
}

/// The included photos as solved, for framing.
pub(crate) struct SolvedSet {
    pub(crate) cameras: Vec<CameraPose>,
    pub(crate) sizes: Vec<(u32, u32)>,
}

impl SolvedSet {
    /// `cameras` holds one pose per included photo. `None` when a photo's size
    /// cannot be read.
    pub(crate) fn new(
        project: &aurastitch_project::AuraProjectV1,
        cameras: Vec<CameraPose>,
        project_dir: &Path,
    ) -> Option<Self> {
        let sizes: Vec<(u32, u32)> = project
            .images
            .iter()
            .filter(|image| image.enabled)
            .map(|image| {
                aurastitch_core::input::load_image_dimensions(&project_dir.join(&image.image.path))
                    .ok()
            })
            .collect::<Option<_>>()?;
        (!cameras.is_empty() && sizes.len() == cameras.len()).then_some(Self { cameras, sizes })
    }

    /// From the stored solution, when it holds for the project.
    pub(crate) fn stored(
        project: &aurastitch_project::AuraProjectV1,
        project_dir: &Path,
    ) -> Option<Self> {
        if !aurastitch_project::camera_solution_is_current(project) {
            return None;
        }
        let poses = &project.camera_solution.as_ref()?.poses;
        let cameras = project
            .images
            .iter()
            .filter(|image| image.enabled)
            .map(|image| poses.get(&image.id).cloned())
            .collect::<Option<_>>()?;
        Self::new(project, cameras, project_dir)
    }

    pub(crate) fn optimal_output(&self) -> Option<OptimalOutput> {
        aurastitch_core::panorama::compute_optimal_output(&self.cameras, &self.sizes)
    }

    /// Set `parts` back to automatic. The crop follows whenever the view
    /// changes, because it is a part of that view's canvas.
    pub(crate) fn reframe(&self, editor: &mut EditorState, parts: &[FramePart]) -> Option<()> {
        let automatic = self.optimal_output()?;
        let before = view_of(editor);
        if parts.contains(&FramePart::Projection) {
            editor.projection = automatic.suggested_projection;
            editor.projection_settings = Default::default();
            editor.output_width = automatic.base_width;
            editor.output_height = automatic.base_height;
            editor.global_yaw_deg = automatic.global_yaw_deg;
            (editor.view_offset_u, editor.view_offset_v) = (0.0, 0.0);
            if let Some(hfov) = automatic.rectilinear_hfov_deg {
                // This canvas is only large enough for where it points.
                editor.rectilinear_hfov_deg = Some(hfov);
                editor.global_pitch_deg = automatic.global_pitch_deg;
            }
        }
        if parts.contains(&FramePart::Horizon) {
            // In another projection than the automatic one, upright is level.
            let same = editor.projection == automatic.suggested_projection;
            (editor.global_pitch_deg, editor.global_roll_deg) = if same {
                (automatic.global_pitch_deg, automatic.global_roll_deg)
            } else {
                (0.0, 0.0)
            };
        }
        let now = view_of(editor);
        let follows = now != before && editor.crop_rect.is_some();
        if parts.contains(&FramePart::Crop) || follows {
            let mut framed = editor.clone();
            automatic.apply_to(&mut framed);
            framed.global_pitch_deg = automatic.global_pitch_deg;
            framed.global_roll_deg = automatic.global_roll_deg;
            (framed.view_offset_u, framed.view_offset_v) = (0.0, 0.0);
            editor.crop_rect = if now == view_of(&framed) {
                Some(automatic.crop)
            } else {
                covered_crop(editor, &self.cameras, &self.sizes)
            };
        }
        Some(())
    }
}

/// Everything that decides where a direction lands on the canvas.
fn view_of(editor: &EditorState) -> (Projection, (u32, u32), [f64; 10]) {
    let settings = editor.projection_settings_clamped();
    let rectilinear = editor.projection == Projection::Rectilinear;
    (
        editor.projection,
        editor.base_size(),
        [
            editor.global_yaw_deg,
            editor.global_pitch_deg,
            editor.global_roll_deg,
            editor.view_offset_u,
            editor.view_offset_v,
            if rectilinear {
                editor.rectilinear_hfov_deg_or_default()
            } else {
                0.0
            },
            settings.equirectangular_compression,
            settings.cylindrical_compression,
            settings.mercator_compression,
            settings.vedutismo_compression,
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set() -> SolvedSet {
        let camera = |yaw: f64| CameraPose {
            rotation: aurastitch_core::euler::rotation_matrix_from_yaw_pitch_roll_deg(
                yaw, 0.0, 0.0,
            ),
            focal_length_px: 1000.0,
            lens: None,
            ca: None,
            translation: None,
        };
        SolvedSet {
            cameras: vec![camera(-20.0), camera(20.0)],
            sizes: vec![(1200, 800); 2],
        }
    }

    fn framed(set: &SolvedSet) -> EditorState {
        let mut editor = EditorState::default();
        set.optimal_output().unwrap().apply_to(&mut editor);
        editor
    }

    fn json(editor: &EditorState) -> serde_json::Value {
        serde_json::to_value(editor).unwrap()
    }

    #[test]
    fn all_parts_give_the_framing_of_a_fresh_alignment() {
        let set = set();
        let mut editor = framed(&set);
        let fresh = json(&editor);
        editor.projection = Projection::Mercator;
        editor.output_width = 500;
        editor.global_yaw_deg = 12.0;
        editor.global_roll_deg = 3.0;
        editor.view_offset_u = 0.1;
        editor.crop_rect = None;
        let all = [FramePart::Projection, FramePart::Horizon, FramePart::Crop];
        set.reframe(&mut editor, &all).unwrap();
        assert_eq!(json(&editor), fresh);
    }

    #[test]
    fn one_part_leaves_the_others_as_they_are() {
        let set = set();
        let automatic = framed(&set);

        let mut editor = automatic.clone();
        let custom = aurastitch_core::panorama::CropRect {
            x: 5,
            y: 5,
            width: 50,
            height: 40,
        };
        editor.crop_rect = Some(custom);
        // Nothing to level: the crop of the user stays.
        set.reframe(&mut editor, &[FramePart::Horizon]).unwrap();
        assert_eq!(editor.crop_rect, Some(custom));
        set.reframe(&mut editor, &[FramePart::Crop]).unwrap();
        assert_eq!(editor.crop_rect, automatic.crop_rect);

        editor.global_roll_deg = 10.0;
        set.reframe(&mut editor, &[FramePart::Crop]).unwrap();
        assert_eq!(editor.global_roll_deg, 10.0);
        let turned = editor.crop_rect.unwrap();
        assert!(turned.height > automatic.crop_rect.unwrap().height);
        // Levelled, the turned crop makes no sense any more.
        set.reframe(&mut editor, &[FramePart::Horizon]).unwrap();
        assert_eq!(json(&editor), json(&automatic));
    }
}
