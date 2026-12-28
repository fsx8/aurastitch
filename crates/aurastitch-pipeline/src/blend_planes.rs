//! Blend planes output (Create Panorama ▸ LDR ▸ Blend planes).
//!
//! A blend plane is a **per-exposure-group blended panorama** (NOT a
//! per-source contribution plane): source images are grouped by exposure
//! level (distinct `(exposure time, ISO, aperture)` EXIF triple; unknown
//! exposure = one group; identical exposure = a single plane) and each group
//! is blended to its own full-canvas RGBA 8-bit LZW TIFF named
//! `<output stem>_exposure_<n>.tif` written next to the panorama
//! (`pano.tif` → `pano_exposure_1.tif`).
//!
//! Shape (matching `aurastitch_core::blend_planes`, which owns grouping /
//! naming / format gating / the plane TIFF writer): this module orchestrates
//! the per-group composite over final-render artifacts and reuses the
//! existing CPU reference composite machinery ([`CpuFeatherRenderer`],
//! feather-weighted per-tile composite with its own existing tile loop — no
//! new hand-rolled tile scheduling) against the *same* canvas/editor the
//! main render used, so a plane lines up pixel-for-pixel with the panorama.
//! Alpha carries group coverage (255 where any group image contributed, 0
//! elsewhere), which is what downstream HDR merge tools consume.
//!
//! Deliberate simplifications (documented, deterministic):
//! - The per-group composite applies **no exposure gains / vignetting**: those
//!   solves harmonize exposure *across* levels, and a blend plane must preserve
//!   its group's native exposure for HDR merging.
//! - Planes use feather weighting rather than the multiband/seam profile of
//!   the main render: overlap within one exposure level is intra-level, and
//!   the CPU feather composite is the repo's reference blend.
//! - CPU reference only; no GPU path.
//! - **Patches never appear in planes.** Patches are a post-blend overlay stage
//!   on the main output; the per-group plane composite re-runs the blend
//!   without them. That is coherent for a single plane (the plane is the
//!   pre-patch blend) and is exactly why >1 plane + patches is rejected — see
//!   [`validate_patches_single_plane_precondition`].
//!
//! HDR (blend first, then merge): the [`render_hdr_blend_planes`] variant
//! renders each group's composite in **scene-linear f32** (no sRGB encode,
//! values above 1.0 survive) and [`write_rendered_hdr_blend_planes`] writes it
//! radiance-normalized by the group's exposure scale into the same
//! `<stem>_exposure_<n>.tif` names (32-bit-float IEEEFP TIFFs whose luminances
//! match those of the merged HDR panorama). [`merge_hdr_blend_planes`] is the
//! merge-using consumption: `HdrMergeUsing::TrueHdr` radiance-merges the planes
//! (`aurastitch_core::hdr::merge_planes_to_radiance`) into an f32 radiance map,
//! `HdrMergeUsing::ExposureFusion` Mertens-fuses them directly to LDR. Exposure
//! scales come from the representative `ExposureLevelKey::exposure_scale` per
//! group and must be known for every group (unknown-exposure projects cannot
//! HDR-merge; error, not guess).

use std::path::{Path, PathBuf};

use aurastitch_core::render::{CpuFeatherRenderer, InMemoryTiledOutput, MaskImage};
use aurastitch_project::AuraProjectV1;

use crate::FinalArtifacts;

/// Result of a blend-planes emission: one plane path per group, in plane
/// order (darkest exposure level first; see
/// `aurastitch_core::blend_planes::group_images_by_exposure_level`).
#[derive(Debug, Clone, PartialEq)]
pub struct BlendPlanesWritten {
    /// The image-index groups behind each plane (indexes into the enabled
    /// image set the artifacts were computed from).
    pub groups: Vec<Vec<usize>>,
    /// `<stem>_exposure_<n>.tif` paths actually written (same order as
    /// `groups`).
    pub plane_paths: Vec<PathBuf>,
}

/// Rendered (not yet written) blend planes: the shared intermediate for the
/// standalone `<stem>_exposure_<n>.tif` emission and the layered bundle's named
/// "Exposure N" layers, so both destinations carry identical pixels
/// without re-running the composite.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedBlendPlanes {
    /// The image-index groups behind each plane (indexes into the enabled
    /// image set the artifacts were computed from).
    pub groups: Vec<Vec<usize>>,
    /// Full-canvas RGBA 8-bit plane content per group (same order).
    pub planes: Vec<image::RgbaImage>,
}

/// Group the project's images into exposure levels using each image's EXIF
/// summary (`project.images[i].exif`; indexes are into `project.images` —
/// pass the same enabled-only project the render artifacts were computed
/// from).
pub fn exposure_groups_for_project(project: &AuraProjectV1) -> Vec<Vec<usize>> {
    let keys: Vec<aurastitch_core::blend_planes::ExposureLevelKey> = project
        .images
        .iter()
        .map(|img| aurastitch_core::blend_planes::exposure_level_key(img.exif.as_ref()))
        .collect();
    aurastitch_core::blend_planes::group_images_by_exposure_level(&keys)
}

/// Patches require a single blend plane.
///
/// Our patches are non-destructive post-blend overlays applied to the **main
/// output only** — the per-group plane composite never sees them (the plane
/// renderer passes no patches). With a single exposure group that is a
/// coherent, documented split (plane = pre-patch blend). With **more than one**
/// plane the semantics are undefined: the main output interleave-blends content
/// from several exposure groups and then patches it, while each plane is one
/// group's pre-patch blend, so the planes an HDR merge would consume silently
/// miss every patch. That silent wrongness is why this is a hard **error**, not
/// a warning.
///
/// Call this **before** spending render time (CLI export / batch runner /
/// desktop create / engine all precheck); [`write_blend_planes_with_groups`]
/// re-enforces it at emission time so no caller can skip it. Disabled patches
/// are inert and do not trigger the precondition.
pub fn validate_patches_single_plane_precondition(project: &AuraProjectV1) -> anyhow::Result<()> {
    if project.patches.iter().any(|p| p.enabled) {
        ensure_single_plane_for_patches(project)
    } else {
        Ok(())
    }
}

/// Shared error body for the single-blend-plane precondition, keyed on the
/// already-computed exposure groups.
fn ensure_single_plane_for_patches(project: &AuraProjectV1) -> anyhow::Result<()> {
    let groups = exposure_groups_for_project(project);
    if groups.len() > 1 {
        anyhow::bail!(
            "patches require a single blend plane: this project's exposure grouping \
             produces {} blend planes; disable blend planes (output.blend_planes) or \
             make the source exposures uniform",
            groups.len()
        );
    }
    Ok(())
}

/// Compute the exposure-level groups from `artifacts` and write one blend
/// plane per group next to the panorama output (`panorama_output` is the
/// main output path; planes are named `<stem>_exposure_<n>.tif` in the same
/// directory).
///
/// Gated by the caller on `project.output.blend_planes`; rejects DNG output
/// with the parity error before writing anything. With the flag off the
/// caller never invokes this, so the historical render path stays
/// byte-identical.
pub fn write_blend_planes(
    artifacts: &FinalArtifacts,
    panorama_output: &Path,
) -> anyhow::Result<BlendPlanesWritten> {
    let groups = exposure_groups_for_project(&artifacts.project);
    write_blend_planes_with_groups(artifacts, panorama_output, &groups)
}

/// Render (without writing) one blend plane per exposure group. Split from
/// [`write_blend_planes_with_groups`] so a caller that needs the planes in
/// two destinations (standalone `_exposure_<n>.tif` files next to the panorama
/// plus the layered bundle's named plane layers) renders the composite once.
///
/// Runs the same validations as the writer (format gate, patch
/// precondition, group sanity) so a caller cannot bypass them by rendering
/// directly.
pub fn render_blend_planes(artifacts: &FinalArtifacts) -> anyhow::Result<RenderedBlendPlanes> {
    let groups = exposure_groups_for_project(&artifacts.project);
    render_blend_planes_with_groups(artifacts, &groups)
}

/// Render one blend plane per already-computed `group` (image indexes into
/// the artifacts' image set).
pub fn render_blend_planes_with_groups(
    artifacts: &FinalArtifacts,
    groups: &[Vec<usize>],
) -> anyhow::Result<RenderedBlendPlanes> {
    aurastitch_core::blend_planes::validate_output_format(
        artifacts.project.output.format.as_str(),
    )?;
    if groups.is_empty() {
        anyhow::bail!("blend planes requested but there are no exposure groups");
    }
    // Single-blend-plane rule for patches (see
    // `validate_patches_single_plane_precondition`): re-enforced here so a
    // caller that skipped the pre-render check still fails loudly instead of
    // emitting planes that silently miss every patch.
    if artifacts.project.patches.iter().any(|p| p.enabled) {
        ensure_single_plane_for_patches(&artifacts.project)?;
    }
    if artifacts.images.len() != artifacts.cameras.len() {
        anyhow::bail!(
            "blend planes: artifacts image/camera count mismatch ({} vs {})",
            artifacts.images.len(),
            artifacts.cameras.len()
        );
    }

    let renderer = CpuFeatherRenderer::default();
    let mut planes = Vec::with_capacity(groups.len());
    for (plane_index, group) in groups.iter().enumerate() {
        if group.is_empty() || group.iter().any(|&i| i >= artifacts.images.len()) {
            anyhow::bail!("blend planes: exposure group {plane_index} references unknown images");
        }

        // Subset images/cameras/masks to the group. Mask keys remap to the
        // subset positions (the composite renderer indexes both by subset
        // position).
        let images: Vec<image::DynamicImage> =
            group.iter().map(|&i| artifacts.images[i].clone()).collect();
        let cameras: Vec<aurastitch_core::types::CameraPose> = group
            .iter()
            .map(|&i| artifacts.cameras[i].clone())
            .collect();
        let masks: std::collections::BTreeMap<u32, MaskImage> = group
            .iter()
            .enumerate()
            .filter_map(|(sub, &i)| {
                artifacts
                    .masks
                    .get(&(i as u32))
                    .map(|m| (sub as u32, m.clone()))
            })
            .collect();

        let mut out = InMemoryTiledOutput::default();
        renderer.render_with_editor(
            &images,
            &cameras,
            &artifacts.project.editor,
            &masks,
            &[],
            &mut out,
        )?;
        planes.push(out.into_image_rgba8().map_err(|e| anyhow::anyhow!("{e}"))?);
    }

    Ok(RenderedBlendPlanes {
        groups: groups.to_vec(),
        planes,
    })
}

/// Write one blend plane per already-computed `group` (image indexes into
/// the artifacts' image set). Split from [`write_blend_planes`] so callers
/// with an out-of-band grouping (and tests) can drive the composite
/// directly.
pub fn write_blend_planes_with_groups(
    artifacts: &FinalArtifacts,
    panorama_output: &Path,
    groups: &[Vec<usize>],
) -> anyhow::Result<BlendPlanesWritten> {
    let rendered = render_blend_planes_with_groups(artifacts, groups)?;
    let plane_paths = write_rendered_blend_planes(panorama_output, &rendered)?;
    Ok(BlendPlanesWritten {
        groups: rendered.groups,
        plane_paths,
    })
}

/// Write already-rendered planes as `<stem>_exposure_<n>.tif` next to the
/// panorama output. Split from [`write_blend_planes_with_groups`] so the
/// desktop create flow can render once and write both destinations.
pub fn write_rendered_blend_planes(
    panorama_output: &Path,
    rendered: &RenderedBlendPlanes,
) -> anyhow::Result<Vec<PathBuf>> {
    let mut plane_paths = Vec::with_capacity(rendered.planes.len());
    for (plane_index, plane) in rendered.planes.iter().enumerate() {
        let path =
            aurastitch_core::blend_planes::blend_plane_output_path(panorama_output, plane_index);
        aurastitch_core::blend_planes::write_blend_plane_tiff(&path, plane)?;
        plane_paths.push(path);
    }
    Ok(plane_paths)
}

// ---- HDR blend planes (blend-then-merge remnant) ----

/// Rendered (not yet written) **HDR** blend planes: the scene-linear f32
/// counterpart of [`RenderedBlendPlanes`]. `exposure_scales[g]` is the
/// linear exposure scale of group `g` (the representative
/// `ExposureLevelKey::exposure_scale`, `(t / N²) · ISO/100`); the plane
/// carries the group's NATIVE-exposure values and the writer divides by the
/// scale so plane luminances match the merged HDR panorama.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedHdrBlendPlanes {
    /// The image-index groups behind each plane (same contract as
    /// [`RenderedBlendPlanes::groups`]).
    pub groups: Vec<Vec<usize>>,
    /// Full-canvas scene-linear plane content per group (same order).
    pub planes: Vec<aurastitch_core::blend_planes::GroupPlaneF32>,
    /// Linear exposure scale per plane (same order; finite and > 0 — the
    /// renderer rejects unknown scales up front).
    pub exposure_scales: Vec<f64>,
}

/// Per-group exposure scales for the project's exposure groups (same grouping
/// as [`exposure_groups_for_project`]). `None` when any group's representative
/// exposure key lacks a computable scale — HDR plane emission/merging requires
/// every level to carry full EXIF exposure data.
pub fn exposure_scales_for_groups(
    project: &AuraProjectV1,
    groups: &[Vec<usize>],
) -> Option<Vec<f64>> {
    let keys: Vec<aurastitch_core::blend_planes::ExposureLevelKey> = project
        .images
        .iter()
        .map(|img| aurastitch_core::blend_planes::exposure_level_key(img.exif.as_ref()))
        .collect();
    let mut scales = Vec::with_capacity(groups.len());
    for group in groups {
        let member = group.first()?;
        let scale = keys.get(*member)?.exposure_scale()?;
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        scales.push(scale);
    }
    Some(scales)
}

/// Render (without writing) one **HDR** blend plane per exposure group:
/// the scene-linear f32 variant of [`render_blend_planes`]. Runs the same
/// validations as the LDR renderer (format gate, patch precondition, group
/// sanity) and additionally rejects any group whose exposure scale is
/// unknown — a radiance merge without known scales would guess.
pub fn render_hdr_blend_planes(
    artifacts: &FinalArtifacts,
) -> anyhow::Result<RenderedHdrBlendPlanes> {
    let groups = exposure_groups_for_project(&artifacts.project);
    render_hdr_blend_planes_with_groups(artifacts, &groups)
}

/// Render one HDR blend plane per already-computed `group` (image indexes
/// into the artifacts' image set).
pub fn render_hdr_blend_planes_with_groups(
    artifacts: &FinalArtifacts,
    groups: &[Vec<usize>],
) -> anyhow::Result<RenderedHdrBlendPlanes> {
    aurastitch_core::blend_planes::validate_output_format(
        artifacts.project.output.format.as_str(),
    )?;
    if groups.is_empty() {
        anyhow::bail!("HDR blend planes requested but there are no exposure groups");
    }
    // Same patch precondition as the LDR renderer (see
    // `validate_patches_single_plane_precondition`): planes never carry
    // patches, so >1 plane + patches stays a hard error.
    if artifacts.project.patches.iter().any(|p| p.enabled) {
        ensure_single_plane_for_patches(&artifacts.project)?;
    }
    if artifacts.images.len() != artifacts.cameras.len() {
        anyhow::bail!(
            "HDR blend planes: artifacts image/camera count mismatch ({} vs {})",
            artifacts.images.len(),
            artifacts.cameras.len()
        );
    }
    let exposure_scales =
        exposure_scales_for_groups(&artifacts.project, groups).ok_or_else(|| {
            anyhow::anyhow!(
                "HDR blend planes require every exposure level to carry full EXIF exposure \
                 data (exposure time, f-number, ISO); at least one group has none, so its \
                 radiance scale is unknown"
            )
        })?;

    let editor = &artifacts.project.editor;
    let mut planes = Vec::with_capacity(groups.len());
    for (plane_index, group) in groups.iter().enumerate() {
        if group.is_empty() || group.iter().any(|&i| i >= artifacts.images.len()) {
            anyhow::bail!(
                "HDR blend planes: exposure group {plane_index} references unknown images"
            );
        }
        let images: Vec<image::DynamicImage> =
            group.iter().map(|&i| artifacts.images[i].clone()).collect();
        let cameras: Vec<aurastitch_core::types::CameraPose> = group
            .iter()
            .map(|&i| artifacts.cameras[i].clone())
            .collect();
        let masks: std::collections::BTreeMap<u32, MaskImage> = group
            .iter()
            .enumerate()
            .filter_map(|(sub, &i)| {
                artifacts
                    .masks
                    .get(&(i as u32))
                    .map(|m| (sub as u32, m.clone()))
            })
            .collect();
        planes.push(aurastitch_core::blend_planes::render_group_plane_f32(
            &images, &cameras, editor, &masks, "z",
        )?);
    }

    Ok(RenderedHdrBlendPlanes {
        groups: groups.to_vec(),
        planes,
        exposure_scales,
    })
}

/// Write already-rendered HDR planes as `<stem>_exposure_<n>.tif` next to the
/// panorama output (same names as the LDR writer — one format per flag,
/// enforced by the mutually-exclusive project validation), each sample
/// divided by the plane's exposure scale so plane luminances match the
/// merged HDR panorama (32-bit-float IEEEFP TIFF, Deflate — the repo's HDR
/// TIFF conventions).
pub fn write_rendered_hdr_blend_planes(
    panorama_output: &Path,
    rendered: &RenderedHdrBlendPlanes,
) -> anyhow::Result<Vec<PathBuf>> {
    if rendered.planes.len() != rendered.exposure_scales.len() {
        anyhow::bail!(
            "HDR blend planes: plane/scale count mismatch ({} vs {})",
            rendered.planes.len(),
            rendered.exposure_scales.len()
        );
    }
    let mut plane_paths = Vec::with_capacity(rendered.planes.len());
    for (plane_index, (plane, &scale)) in rendered
        .planes
        .iter()
        .zip(&rendered.exposure_scales)
        .enumerate()
    {
        let path =
            aurastitch_core::blend_planes::blend_plane_output_path(panorama_output, plane_index);
        aurastitch_core::blend_planes::write_blend_plane_hdr_tiff(&path, plane, scale)?;
        plane_paths.push(path);
    }
    Ok(plane_paths)
}

/// The merge-using consumption result: which arm produced what.
#[derive(Debug, Clone, PartialEq)]
pub enum MergedBlendPlanes {
    /// `HdrMergeUsing::TrueHdr`: the planes merged into a scene-linear f32
    /// radiance map (tone mapping applies downstream as the view transform).
    Radiance(image::ImageBuffer<image::Rgb<f32>, Vec<f32>>),
    /// `HdrMergeUsing::ExposureFusion`: the planes Mertens-fused directly to
    /// a tone-mapped LDR panorama (opaque RGBA8, sRGB-encoded).
    Ldr(image::RgbaImage),
}

/// Merge already-rendered HDR planes per the project's
/// `photometric.hdr_merge_using` selector ("Merge the blend
/// planes using:").
///
/// - `TrueHdr` → [`MergedBlendPlanes::Radiance`] via
///   `aurastitch_core::hdr::merge_planes_to_radiance` (midtone-weighted,
///   exposure-scale-normalized plane merge).
/// - `ExposureFusion` → [`MergedBlendPlanes::Ldr`] via the repo's Mertens
///   score (`aurastitch_core::blend::score::fusion_score_tile`, default
///   weights/sigma — the same well-exposedness score the
///   `photometric.exposure_fusion` render path uses): per pixel the planes'
///   scores weight their linear values, then the fused linear pixel is
///   sRGB-encoded. Uncovered pixels score 0 everywhere → black.
pub fn merge_hdr_blend_planes(
    rendered: &RenderedHdrBlendPlanes,
    merge_using: aurastitch_core::hdr::HdrMergeUsing,
) -> anyhow::Result<MergedBlendPlanes> {
    match merge_using {
        aurastitch_core::hdr::HdrMergeUsing::TrueHdr => {
            let scales_f32: Vec<f32> = rendered.exposure_scales.iter().map(|&s| s as f32).collect();
            Ok(MergedBlendPlanes::Radiance(
                aurastitch_core::hdr::merge_planes_to_radiance(&rendered.planes, &scales_f32)?,
            ))
        }
        aurastitch_core::hdr::HdrMergeUsing::ExposureFusion => {
            let Some(first) = rendered.planes.first() else {
                anyhow::bail!("HDR blend planes: nothing to fuse");
            };
            let (w, h) = first.dimensions();
            let px = (w as usize) * (h as usize);
            let mut fused_linear = vec![0.0f32; px * 3];
            let mut sum_w = vec![0.0f32; px];
            for plane in &rendered.planes {
                if plane.dimensions() != (w, h) {
                    anyhow::bail!(
                        "HDR blend planes: plane dimensions mismatch during fusion \
                         ({}x{} expected {w}x{h})",
                        plane.width,
                        plane.height
                    );
                }
                let scores = aurastitch_core::blend::score::fusion_score_tile(
                    &plane.rgb,
                    &plane.coverage,
                    w,
                    h,
                );
                for (p, &s) in scores.iter().enumerate() {
                    if s <= 0.0 {
                        continue;
                    }
                    let b = p * 3;
                    fused_linear[b] += s * plane.rgb[b];
                    fused_linear[b + 1] += s * plane.rgb[b + 1];
                    fused_linear[b + 2] += s * plane.rgb[b + 2];
                    sum_w[p] += s;
                }
            }
            let mut out = image::RgbaImage::new(w, h);
            for (p, px_out) in out.pixels_mut().enumerate() {
                let base = p * 3;
                let sw = sum_w[p];
                let lin = [
                    fused_linear[base] / sw.max(1e-12),
                    fused_linear[base + 1] / sw.max(1e-12),
                    fused_linear[base + 2] / sw.max(1e-12),
                ];
                *px_out = image::Rgba([
                    aurastitch_core::color::transfer::linear_f32_to_srgb_u8(lin[0]),
                    aurastitch_core::color::transfer::linear_f32_to_srgb_u8(lin[1]),
                    aurastitch_core::color::transfer::linear_f32_to_srgb_u8(lin[2]),
                    if sw > 0.0 { 255 } else { 0 },
                ]);
            }
            Ok(MergedBlendPlanes::Ldr(out))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use aurastitch_core::ba_backend::BaBackend;
    use aurastitch_core::observations::schema::ObservationsV2;
    use aurastitch_core::photometric::exposure::ExposureResult;
    use aurastitch_core::types::BundleResultV2;
    use aurastitch_core::types::CameraPose;
    use aurastitch_project::samples::{write_sample_project, SampleProjectKind};
    use aurastitch_project::{OutputSettingsV1, ProjectImageV1};

    fn identity_camera(focal_px: f64) -> CameraPose {
        CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: focal_px,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    fn image_with_exif(
        exposure_time_secs: Option<f64>,
        f_number: Option<f64>,
        iso: Option<u32>,
    ) -> ProjectImageV1 {
        ProjectImageV1 {
            id: 0,
            image: aurastitch_project::ImageRef {
                path: PathBuf::from("a.png"),
                content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            exif: Some(aurastitch_core::exif::ExifSummary {
                exposure_time: exposure_time_secs,
                f_number,
                iso,
                ..Default::default()
            }),
            source_metadata: None,
            camera_metadata_override: None,
            lens_group_id: None,
            exposure_group_id: None,
            wb_group_id: None,
            wb_kelvin_offset: 0,
            wb_tint_offset: 0.0,
            enabled: true,
            viewpoint_correction: false,
            priority: 0,
            blend_priority: 100,
            exposure_gain_rgb: None,
            bracket_id: None,
            exposure_value: None,
            embedded_lens_profile: None,
            unplaced: None,
        }
    }

    fn artifacts_with(
        images: Vec<image::DynamicImage>,
        cameras: Vec<CameraPose>,
        project_images: Vec<ProjectImageV1>,
        format: &str,
    ) -> FinalArtifacts {
        let output = OutputSettingsV1 {
            format: format.to_string(),
            ..Default::default()
        };
        let mut project = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: aurastitch_core::types::StitchMode::Panorama,
            planar: Default::default(),
            images: project_images,
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: BTreeMap::new(),
            image_response_curves: BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: aurastitch_project::PhotometricSettingsV1::default(),
            output,
            color_management: aurastitch_project::ColorManagementSettingsV1::default(),
            metadata: aurastitch_project::ProjectMetadataV1::default(),
            metadata_placement:
                aurastitch_project::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: aurastitch_project::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        project.editor.output_width = 32;
        project.editor.output_height = 24;
        FinalArtifacts {
            project,
            images,
            sensor_clipping: Vec::new(),
            masks: Default::default(),
            obs_schema: ObservationsV2 {
                version: 2,
                observations: Vec::new(),
                image_sizes: Vec::new(),
                initial_cameras: Vec::new(),
                lens_groups: Vec::new(),
                image_lens_group_ids: Vec::new(),
                optimize: Default::default(),
                viewpoint_images: Vec::new(),
                rig: None,
            },
            ba: BundleResultV2 {
                version: 2,
                cameras: Vec::new(),
                lens_groups: Vec::new(),
                image_lens_group_ids: Vec::new(),
                mean_reprojection_error: 0.0,
                median_reprojection_error: 0.0,
                iterations: 0,
                converged: false,
                warnings: Vec::new(),
            },
            cameras,
            exposure: ExposureResult {
                gains: Vec::new(),
                warnings: Vec::new(),
                edges_used: Vec::new(),
            },
            vignetting: None,
            chromatic_aberration: None,
            localwarp: None,
            localwarp_retained: Vec::new(),
            deghost: None,
            seam: None,
        }
    }

    fn flat_image(w: u32, h: u32, rgb: [u8; 3]) -> image::DynamicImage {
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([rgb[0], rgb[1], rgb[2], 255]),
        ))
    }

    #[test]
    fn two_groups_emit_two_planes_with_alpha_coverage_and_probe_names() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();

        // Two full-frame images at the same canvas with distinct constant
        // colors; distinct exposure EXIF → two groups → two planes.
        let artifacts = artifacts_with(
            vec![
                flat_image(32, 24, [200, 20, 20]),
                flat_image(32, 24, [20, 20, 200]),
            ],
            vec![identity_camera(60.0), identity_camera(60.0)],
            vec![
                image_with_exif(Some(1.0 / 60.0), Some(2.8), Some(100)),
                image_with_exif(Some(1.0 / 500.0), Some(2.8), Some(100)),
            ],
            "tiff",
        );

        let pano_out = dir.path().join("pano.tif");
        let written = write_blend_planes(&artifacts, &pano_out).unwrap();

        // Darkest exposure level first (probe ordering); members keep input
        // order.
        assert_eq!(written.groups, vec![vec![1], vec![0]]);
        assert_eq!(
            written.plane_paths,
            vec![
                dir.path().join("pano_exposure_1.tif"),
                dir.path().join("pano_exposure_2.tif")
            ]
        );
        assert!(
            !pano_out.try_exists().unwrap(),
            "this helper writes planes only"
        );

        // Alpha carries group coverage; the composite is hard-edged (either
        // fully covered or fully empty), and each plane is that group's own
        // blend (a single-image group reproduces its image at the canvas
        // center; sRGB decode/encode round-trips ±1 quantization).
        let plane0 = image::open(&written.plane_paths[0]).unwrap().to_rgba8();
        let plane1 = image::open(&written.plane_paths[1]).unwrap().to_rgba8();
        for plane in [&plane0, &plane1] {
            assert_eq!(plane.dimensions(), (32, 24), "full-canvas plane");
            for p in plane.pixels() {
                assert!(
                    p.0[3] == 0 || p.0[3] == 255,
                    "alpha must be pure coverage, got {}",
                    p.0[3]
                );
            }
            assert_eq!(plane.get_pixel(16, 12).0[3], 255, "canvas center covered");
        }
        let center0 = plane0.get_pixel(16, 12).0;
        assert!(
            (i16::from(center0[0]) - 20).abs() <= 1 && (i16::from(center0[2]) - 200).abs() <= 1,
            "plane 0 = darkest group (image 1, blue): {center0:?}"
        );
        let center1 = plane1.get_pixel(16, 12).0;
        assert!(
            (i16::from(center1[0]) - 200).abs() <= 1 && (i16::from(center1[2]) - 20).abs() <= 1,
            "plane 1 = brighter group (image 0, red): {center1:?}"
        );
    }

    #[test]
    fn single_exposure_group_emits_one_plane() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();

        // Identical exposure triples (and the images themselves) → a single
        // plane blending both images.
        let artifacts = artifacts_with(
            vec![
                flat_image(16, 16, [128, 128, 128]),
                flat_image(16, 16, [128, 128, 128]),
            ],
            vec![identity_camera(60.0), identity_camera(60.0)],
            vec![
                image_with_exif(Some(0.01), Some(4.0), Some(200)),
                image_with_exif(Some(0.01), Some(4.0), Some(200)),
            ],
            "tiff16",
        );

        let written = write_blend_planes(&artifacts, &dir.path().join("pano.tif")).unwrap();
        assert_eq!(written.groups, vec![vec![0, 1]]);
        assert_eq!(
            written.plane_paths,
            vec![dir.path().join("pano_exposure_1.tif")]
        );
    }

    #[test]
    fn render_then_write_matches_the_one_shot_writer_byte_for_byte() {
        // The render/write split exists so the desktop create flow can feed
        // the same rendered planes to both the standalone `_b_N.tif` files
        // and the layered bundle; it must not change the plane bytes.
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();

        let artifacts = artifacts_with(
            vec![
                flat_image(32, 24, [200, 20, 20]),
                flat_image(32, 24, [20, 20, 200]),
            ],
            vec![identity_camera(60.0), identity_camera(60.0)],
            vec![
                image_with_exif(Some(1.0 / 60.0), Some(2.8), Some(100)),
                image_with_exif(Some(1.0 / 500.0), Some(2.8), Some(100)),
            ],
            "tiff",
        );

        // One-shot writer.
        let a_dir = tempfile::tempdir_in(&target_dir).unwrap();
        let written = write_blend_planes(&artifacts, &a_dir.path().join("pano.tif")).unwrap();

        // Split render + write.
        let b_dir = tempfile::tempdir_in(&target_dir).unwrap();
        let rendered = render_blend_planes(&artifacts).unwrap();
        assert_eq!(rendered.groups, written.groups);
        let split_paths =
            write_rendered_blend_planes(&b_dir.path().join("pano.tif"), &rendered).unwrap();

        assert_eq!(written.plane_paths.len(), split_paths.len());
        for (one_shot, split) in written.plane_paths.iter().zip(&split_paths) {
            assert_eq!(
                std::fs::read(one_shot).unwrap(),
                std::fs::read(split).unwrap(),
                "plane {} bytes must be identical",
                one_shot.display()
            );
        }
        let _ = dir;
    }

    #[test]
    fn render_blend_planes_rejects_dng_before_rendering() {
        let artifacts = artifacts_with(
            vec![flat_image(8, 8, [90, 90, 90])],
            vec![identity_camera(60.0)],
            vec![image_with_exif(None, None, None)],
            "dng",
        );
        let err = render_blend_planes(&artifacts).unwrap_err().to_string();
        assert!(err.contains("not available for DNG output"), "{err}");
    }

    #[test]
    fn dng_output_is_rejected_before_any_write() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();

        let artifacts = artifacts_with(
            vec![flat_image(8, 8, [90, 90, 90])],
            vec![identity_camera(60.0)],
            vec![image_with_exif(None, None, None)],
            "dng",
        );

        let err = write_blend_planes(&artifacts, &dir.path().join("pano.tif"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("not available for DNG output"), "{err}");
        assert!(
            dir.path().read_dir().unwrap().next().is_none(),
            "no files written on rejection"
        );
    }

    fn test_patch() -> aurastitch_core::patch::Patch {
        aurastitch_core::patch::Patch::new(
            "p0".to_string(),
            "patch".to_string(),
            aurastitch_core::panorama::CropRect {
                x: 0,
                y: 0,
                width: 4,
                height: 4,
            },
            aurastitch_core::patch::PatchSource::Image {
                image_id: 0,
                viewpoint_correction: false,
            },
        )
    }

    #[test]
    fn patches_with_multiple_blend_planes_are_rejected() {
        // Two exposure groups + an enabled patch: the single-blend-plane rule
        // must fail at both the pre-render check and the emission guard.
        let mut artifacts = artifacts_with(
            vec![
                flat_image(32, 24, [200, 20, 20]),
                flat_image(32, 24, [20, 20, 200]),
            ],
            vec![identity_camera(60.0), identity_camera(60.0)],
            vec![
                image_with_exif(Some(1.0 / 60.0), Some(2.8), Some(100)),
                image_with_exif(Some(1.0 / 500.0), Some(2.8), Some(100)),
            ],
            "tiff",
        );
        artifacts.project.patches.push(test_patch());

        let err = validate_patches_single_plane_precondition(&artifacts.project)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("patches require a single blend plane") && err.contains("2 blend planes"),
            "{err}"
        );

        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let err = write_blend_planes(&artifacts, &dir.path().join("pano.tif"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("patches require a single blend plane"),
            "{err}"
        );
        assert!(
            dir.path().read_dir().unwrap().next().is_none(),
            "no files written on rejection"
        );
    }

    #[test]
    fn patches_with_a_single_blend_plane_pass() {
        let mut artifacts = artifacts_with(
            vec![
                flat_image(16, 16, [128, 128, 128]),
                flat_image(16, 16, [128, 128, 128]),
            ],
            vec![identity_camera(60.0), identity_camera(60.0)],
            vec![
                image_with_exif(Some(0.01), Some(4.0), Some(200)),
                image_with_exif(Some(0.01), Some(4.0), Some(200)),
            ],
            "tiff",
        );
        artifacts.project.patches.push(test_patch());

        validate_patches_single_plane_precondition(&artifacts.project).unwrap();
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let written = write_blend_planes(&artifacts, &dir.path().join("pano.tif")).unwrap();
        assert_eq!(written.plane_paths.len(), 1);
    }

    #[test]
    fn disabled_patches_do_not_trigger_the_single_plane_precondition() {
        let mut artifacts = artifacts_with(
            vec![
                flat_image(32, 24, [200, 20, 20]),
                flat_image(32, 24, [20, 20, 200]),
            ],
            vec![identity_camera(60.0), identity_camera(60.0)],
            vec![
                image_with_exif(Some(1.0 / 60.0), Some(2.8), Some(100)),
                image_with_exif(Some(1.0 / 500.0), Some(2.8), Some(100)),
            ],
            "tiff",
        );
        let mut patch = test_patch();
        patch.enabled = false;
        artifacts.project.patches.push(patch);

        validate_patches_single_plane_precondition(&artifacts.project).unwrap();
    }

    #[test]
    fn exposure_groups_follow_project_exif() {
        let mut project = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: aurastitch_core::types::StitchMode::Panorama,
            planar: Default::default(),
            images: vec![
                image_with_exif(Some(0.01), Some(4.0), Some(100)),
                image_with_exif(Some(0.01), Some(4.0), Some(100)),
                image_with_exif(Some(0.004), Some(4.0), Some(100)),
            ],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: BTreeMap::new(),
            image_response_curves: BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: aurastitch_project::PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: aurastitch_project::ColorManagementSettingsV1::default(),
            metadata: aurastitch_project::ProjectMetadataV1::default(),
            metadata_placement:
                aurastitch_project::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: aurastitch_project::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        for (idx, img) in project.images.iter_mut().enumerate() {
            img.id = idx as u32;
        }
        assert_eq!(
            exposure_groups_for_project(&project),
            vec![vec![2], vec![0, 1]]
        );
        // No images → no groups (the emission rejects that case).
        project.images.clear();
        assert!(exposure_groups_for_project(&project).is_empty());
    }

    #[test]
    fn tutorial_sample_project_end_to_end_emits_a_single_plane() {
        // Full artifacts path over a real synthetic project: alignment +
        // photometric + seam stages all run, then the plane emission reuses
        // their outputs (the tutorial sample has one exposure level → one
        // plane).
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let root = tempfile::tempdir_in(&target_dir).unwrap();
        let written = write_sample_project(SampleProjectKind::TutorialTiny, root.path()).unwrap();
        let project = AuraProjectV1::load_json(&written.project_path).unwrap();

        let mut pipeline = crate::Pipeline::new(root.path().join(".aurastitch-cache"));
        pipeline.set_gpu_enabled(false);
        let artifacts = pipeline
            .compute_final_artifacts(&written.project_path, &project, BaBackend::InProcess)
            .unwrap();

        let pano_out = root.path().join("pano.tif");
        let result = write_blend_planes(&artifacts, &pano_out).unwrap();
        assert_eq!(result.groups.len(), 1, "no bracketing → one plane");
        assert_eq!(result.plane_paths.len(), 1);
        let plane = image::open(&result.plane_paths[0]).unwrap().to_rgba8();
        assert_eq!(
            plane.dimensions(),
            (
                artifacts.project.editor.output_width,
                artifacts.project.editor.output_height
            ),
            "plane shares the main render canvas"
        );
        // Alpha carries group coverage: some pixels are opaque.
        assert!(
            plane.pixels().any(|p| p.0[3] == 255),
            "plane must carry coverage alpha"
        );
    }

    // ---- HDR blend planes (blend-then-merge remnant) ----

    fn srgb_u8(linear: f32) -> u8 {
        aurastitch_core::color::transfer::linear_f32_to_srgb_u8(linear)
    }

    #[test]
    fn hdr_planes_true_hdr_merge_reconstructs_scene_radiance_and_writes_float_tiffs() {
        // Two single-image groups recording the SAME scene radiance R=8.0 at
        // two exposure levels (manual-exposure bracket): the dark group
        // (scale 0.03125) records R·s = 0.25 linear, the bright group
        // (scale 0.0625) records 0.5. True-HDR merge must reconstruct R at
        // the covered center regardless of the midtone weighting (the
        // exposure_scale relationship the writer/merge consume).
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();

        let artifacts = artifacts_with(
            vec![
                flat_image(32, 24, [srgb_u8(0.25); 3]),
                flat_image(32, 24, [srgb_u8(0.5); 3]),
            ],
            vec![identity_camera(60.0), identity_camera(60.0)],
            vec![
                // Dark level: (0.5 / 16) · ISO/100 = 0.03125.
                image_with_exif(Some(0.5), Some(4.0), Some(100)),
                // Bright level: (1.0 / 16) · ISO/100 = 0.0625.
                image_with_exif(Some(1.0), Some(4.0), Some(100)),
            ],
            "tiff",
        );

        let rendered = render_hdr_blend_planes(&artifacts).unwrap();
        // Darkest exposure level first: image 0 (scale 0.03125) is the dark
        // level, image 1 the bright one.
        assert_eq!(rendered.groups, vec![vec![0], vec![1]]);
        assert_eq!(rendered.exposure_scales, vec![0.03125, 0.0625]);
        // The planes carry their NATIVE (recorded) levels, not radiance.
        let (w, _h) = (32u32, 24u32);
        let center = 12 * w as usize + 16;
        assert!(
            (rendered.planes[0].rgb[center * 3] - 0.25).abs() < 0.01,
            "dark plane records its native level, got {}",
            rendered.planes[0].rgb[center * 3]
        );
        assert!((rendered.planes[1].rgb[center * 3] - 0.5).abs() < 0.01);

        let merged =
            merge_hdr_blend_planes(&rendered, aurastitch_core::hdr::HdrMergeUsing::TrueHdr)
                .unwrap();
        let MergedBlendPlanes::Radiance(radiance) = merged else {
            panic!("true_hdr must produce radiance");
        };
        let got = radiance.get_pixel(16, 12).0[0];
        assert!(
            (got - 8.0).abs() < 0.5,
            "true-HDR merge must reconstruct R=8.0, got {got} (8-bit quantization on both \
             recorded levels is the only error source)"
        );

        // The writer normalizes by the scale: plane 0's center radiance is
        // 0.25 / 0.03125 = 8.0, in a 32-bit-float container, under the same
        // `<stem>_exposure_<n>.tif` names as the LDR writer.
        let pano_out = dir.path().join("pano.tif");
        let paths = write_rendered_hdr_blend_planes(&pano_out, &rendered).unwrap();
        assert_eq!(
            paths,
            vec![
                dir.path().join("pano_exposure_1.tif"),
                dir.path().join("pano_exposure_2.tif")
            ]
        );
        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&paths[0]).unwrap())
            .expect("plane tiff decodes");
        match dec.read_image().expect("plane tiff reads") {
            tiff::decoder::DecodingResult::F32(v) => {
                let center_radiance = v[center * 3];
                assert!(
                    (center_radiance - 8.0).abs() < 0.5,
                    "written plane must be radiance-normalized, got {center_radiance}"
                );
            }
            other => panic!("HDR plane must decode as f32, got {other:?}"),
        }
    }

    #[test]
    fn fusion_merge_picks_the_well_exposed_plane_per_pixel() {
        // Per pixel, the default fusion recipe's well-exposedness Gaussian
        // (evaluated on sRGB-ENCODED values, mean 0.5, sigma 0.2; the merge
        // itself blends in LINEAR space) must pull the fused value toward the
        // plane whose RECORDED value is well-exposed there — pixel 0 leans to
        // plane B, pixel 1 to plane A. Exposure scales are inert for fusion
        // (recorded values are scored directly). Expected values are the
        // analytic Σ score·linear / Σ score of the recipe score at these
        // two-pixel planes (encoded luma A: enc(0.05)≈0.2352 / enc(0.5)≈0.7354;
        // the 2-px box blur and the ^0.35 contrast term included).
        let plane = |rgb: Vec<f32>| aurastitch_core::blend_planes::GroupPlaneF32 {
            width: 2,
            height: 1,
            rgb,
            coverage: vec![1.0, 1.0],
        };
        let rendered = RenderedHdrBlendPlanes {
            groups: vec![vec![1], vec![0]],
            planes: vec![
                plane(vec![0.05, 0.05, 0.05, 0.5, 0.5, 0.5]),
                plane(vec![0.5, 0.5, 0.5, 0.05, 0.05, 0.05]),
            ],
            exposure_scales: vec![0.03125, 0.0625],
        };

        // Analytic recipe score per plane pixel: Gaussian(enc luma, σ) ·
        // (box9(enc luma) + floor)^0.35. On this 2×1 tile the horizontal
        // 9-tap edge-replicate blur gives 5 taps at the pixel + 4 at the
        // neighbour (rows replicate the same pair).
        let sigma = aurastitch_core::blend::score::WELL_EXPOSED_SIGMA;
        let enc = |lin: f64| {
            f64::from(aurastitch_core::color::transfer::linear_f32_to_srgb_f32(
                lin as f32,
            ))
        };
        let score = |v: f64, blurred: f64| {
            let d = v - 0.5;
            (-(d * d) / (2.0 * sigma * sigma)).exp() * (blurred + 1e-3 / 255.0).powf(0.35)
        };
        let v_lo = enc(0.05);
        let v_hi = enc(0.5);
        let blur_lo = (5.0 * v_lo + 4.0 * v_hi) / 9.0;
        let blur_hi = (5.0 * v_hi + 4.0 * v_lo) / 9.0;
        let s_a0 = score(v_lo, blur_lo); // plane A, pixel 0 (0.05 linear)
        let s_a1 = score(v_hi, blur_hi); // plane A, pixel 1 (0.5 linear)
        let s_b0 = s_a1;
        let s_b1 = s_a0;
        let fused_lin_0 = (s_a0 * 0.05 + s_b0 * 0.5) / (s_a0 + s_b0);
        let fused_lin_1 = (s_a1 * 0.5 + s_b1 * 0.05) / (s_a1 + s_b1);
        let expected = [srgb_u8(fused_lin_0 as f32), srgb_u8(fused_lin_1 as f32)];
        // The pull must be real and well-exposedness-directed: closer to the
        // well-exposed plane's value than to the crushed one, on both pixels.
        assert!(
            f64::from(expected[0]) > f64::from(srgb_u8(0.05))
                && f64::from(expected[0]) < f64::from(srgb_u8(0.5)),
            "pixel 0 must fuse between the planes, leaning to the well-exposed one: {expected:?}"
        );

        let merged = merge_hdr_blend_planes(
            &rendered,
            aurastitch_core::hdr::HdrMergeUsing::ExposureFusion,
        )
        .unwrap();
        let MergedBlendPlanes::Ldr(fused) = merged else {
            panic!("exposure_fusion must produce LDR");
        };
        assert_eq!(fused.dimensions(), (2, 1));
        for x in 0..2u32 {
            let px = fused.get_pixel(x, 0).0;
            assert_eq!(px[3], 255, "covered fused pixel is opaque");
            for (c, &v) in px.iter().enumerate().take(3) {
                assert!(
                    (i16::from(v) - i16::from(expected[x as usize])).abs() <= 1,
                    "pixel {x} channel {c}: fused {v} must match the analytic recipe fusion \
                     sRGB({})",
                    expected[x as usize]
                );
            }
        }
    }

    #[test]
    fn fusion_merge_leaves_everywhere_uncovered_transparent_black() {
        let rendered = RenderedHdrBlendPlanes {
            groups: vec![vec![0]],
            planes: vec![aurastitch_core::blend_planes::GroupPlaneF32 {
                width: 1,
                height: 1,
                rgb: vec![0.5, 0.5, 0.5],
                coverage: vec![0.0],
            }],
            exposure_scales: vec![0.1],
        };
        let merged = merge_hdr_blend_planes(
            &rendered,
            aurastitch_core::hdr::HdrMergeUsing::ExposureFusion,
        )
        .unwrap();
        let MergedBlendPlanes::Ldr(fused) = merged else {
            panic!("exposure_fusion must produce LDR");
        };
        assert_eq!(fused.get_pixel(0, 0).0, [0, 0, 0, 0]);
    }

    #[test]
    fn hdr_planes_reject_groups_without_known_exposure_scales() {
        // A group whose images carry no EXIF exposure data cannot be
        // radiance-normalized; the renderer must fail up front instead of
        // guessing a scale.
        let artifacts = artifacts_with(
            vec![
                flat_image(32, 24, [128, 128, 128]),
                flat_image(32, 24, [128, 128, 128]),
            ],
            vec![identity_camera(60.0), identity_camera(60.0)],
            vec![
                image_with_exif(None, None, None),
                image_with_exif(Some(1.0), Some(4.0), Some(100)),
            ],
            "tiff",
        );
        let err = render_hdr_blend_planes(&artifacts).unwrap_err().to_string();
        assert!(
            err.contains("full EXIF exposure") && err.contains("scale is unknown"),
            "{err}"
        );
    }
}
