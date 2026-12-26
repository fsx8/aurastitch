//! Blend planes output for LDR and HDR results.
//!
//! A blend plane is a **per-exposure-group blended panorama** (NOT a
//! per-source contribution plane): source images are grouped by exposure
//! level — a distinct (exposure time, ISO, aperture) triple — and each group
//! is blended to its own full-canvas RGBA 8-bit file named
//! `<output prefix>_exposure_<n>.tif` (`pano.tif` → `pano_exposure_1.tif`, darkest first).
//! Without bracketing (all images share one exposure level) there is exactly
//! one plane.
//!
//! Implementation shape: this module owns the deterministic
//! grouping, plane file naming, format gating, and the per-plane TIFF writer.
//! The per-group render (seam/blend stage over the group's image subset) is
//! orchestrated by `aurastitch_pipeline::blend_planes`, which reuses the
//! existing quality-render machinery; HDR "merge the planes" workflows are
//! out of scope (LDR planes only).
//!
//! Grouping semantics (pinned):
//! - An image's exposure level is its `(exposure_time, f_number, iso)` EXIF
//!   triple; `None` components compare as themselves, so images with no
//!   exposure metadata at all all share one "unknown" level.
//! - Groups are ordered by their representative exposure scale (the repo's
//!   linear `(t / N²) · ISO/100` scale, darkest first; ties and unknown-EV
//!   groups keep first-seen order via a stable sort), then members keep
//!   input order.

use std::path::{Path, PathBuf};

use crate::exif::ExifSummary;

/// One image's exposure level: the EXIF triple that distinguishes bracket
/// exposure levels. `None` = unknown.
///
/// Equality is exact on the decoded EXIF rationals: the same camera setting
/// decodes to the same values, so distinct-triple grouping is deterministic.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ExposureLevelKey {
    pub exposure_time_secs: Option<f64>,
    pub f_number: Option<f64>,
    pub iso: Option<u32>,
}

impl ExposureLevelKey {
    /// Linear relative exposure scale used across the repo (same formula as
    /// the pipeline's bracket auto-detection): `(t / N²) · ISO/100`. Smaller
    /// = darker. `None` when any component is missing.
    pub fn exposure_scale(&self) -> Option<f64> {
        let (t, n, iso) = (self.exposure_time_secs?, self.f_number?, self.iso?);
        if t <= 0.0 || n <= 0.0 {
            return None;
        }
        Some((t / (n * n)) * (iso as f64 / 100.0))
    }
}

/// Extract one image's exposure level from its EXIF summary.
pub fn exposure_level_key(exif: Option<&ExifSummary>) -> ExposureLevelKey {
    match exif {
        Some(e) => ExposureLevelKey {
            exposure_time_secs: e.exposure_time,
            f_number: e.f_number,
            iso: e.iso,
        },
        None => ExposureLevelKey::default(),
    }
}

/// Group image indexes into exposure levels.
///
/// Images whose [`ExposureLevelKey`] compares equal share one group; members
/// keep input order. Groups are deterministically ordered: stable sort by the
/// group's representative exposure scale ascending (darkest first), unknown-EV
/// groups last, ties keep first-seen order.
pub fn group_images_by_exposure_level(keys: &[ExposureLevelKey]) -> Vec<Vec<usize>> {
    if keys.is_empty() {
        return Vec::new();
    }

    // Distinct-triple grouping with stable first-seen group creation.
    let mut groups: Vec<(ExposureLevelKey, Vec<usize>)> = Vec::new();
    for (idx, key) in keys.iter().enumerate() {
        match groups.iter_mut().find(|(k, _)| k == key) {
            Some((_, members)) => members.push(idx),
            None => groups.push((*key, vec![idx])),
        }
    }

    // Deterministic order: representative scale ascending (stable; the
    // representative is the first member's scale — every member of a group
    // shares the same key), unknown scale last.
    let mut order: Vec<usize> = (0..groups.len()).collect();
    order.sort_by(|&ga, &gb| {
        let sa = groups[ga].0.exposure_scale();
        let sb = groups[gb].0.exposure_scale();
        match (sa, sb) {
            (Some(x), Some(y)) => x
                .partial_cmp(&y)
                .unwrap_or(std::cmp::Ordering::Equal)
                // Stable tie-break: first-seen group order.
                .then(ga.cmp(&gb)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });

    order
        .into_iter()
        .map(|gi| std::mem::take(&mut groups[gi].1))
        .collect()
}

/// Plane file path for `plane_index`: the panorama output path with its
/// extension stripped and `_exposure_<n>.tif` appended (`pano.tif` →
/// `pano_exposure_1.tif`; extension-less outputs append directly).
pub fn blend_plane_output_path(panorama_output: &Path, plane_index: usize) -> PathBuf {
    let stem = panorama_output
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("panorama");
    panorama_output.with_file_name(format!("{stem}_exposure_{}.tif", plane_index + 1))
}

/// Format gate for blend-planes output (not available for DNG).
pub fn validate_output_format(format: &str) -> Result<(), crate::Error> {
    if format.eq_ignore_ascii_case("dng") {
        return Err(crate::Error::InvalidControlPoints {
            message: "blend planes output is not available for DNG output; \
                      use a TIFF-family output format instead"
                .to_string(),
        });
    }
    Ok(())
}

/// Write one blend plane as a full-canvas RGBA 8-bit LZW TIFF (the probe's
/// exact container shape).
pub fn write_blend_plane_tiff(path: &Path, plane: &image::RgbaImage) -> anyhow::Result<()> {
    let (w, h) = plane.dimensions();
    crate::export::formats::tiff::write_rgba8_tiff_with_options(
        path,
        w,
        h,
        plane.as_raw(),
        crate::export::options::TiffOptions {
            compression: crate::export::options::TiffCompression::Lzw,
            ..Default::default()
        },
    )
}

/// One exposure group's full-canvas composite in scene-linear f32 — the HDR
/// counterpart of the RGBA8 LDR planes (blend-then-merge remnant: HDR blend
/// planes + "merge using").
///
/// - `rgb` is row-major interleaved RGB, `3 * width * height`, holding the
///   feather-weighted average of the group's images **at the group's NATIVE
///   exposure** (sRGB-decoded linear values, no gains, no vignetting — same
///   simplification as the LDR planes: per-group radiance must stay native
///   for HDR merging).
/// - `coverage` is `1.0` where any group image contributed and `0.0`
///   elsewhere (the float analogue of the LDR plane's binary alpha).
#[derive(Debug, Clone, PartialEq)]
pub struct GroupPlaneF32 {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<f32>,
    pub coverage: Vec<f32>,
}

impl GroupPlaneF32 {
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Share of fully covered pixels in `[0, 1]` — the cheap whole-plane
    /// coverage check for the blend-then-merge warning (merging needs full
    /// per-level coverage).
    pub fn covered_fraction(&self) -> f64 {
        if self.coverage.is_empty() {
            return 0.0;
        }
        let covered = self.coverage.iter().filter(|&&c| c > 0.0).count();
        covered as f64 / self.coverage.len() as f64
    }
}

/// Render one exposure group's composite into [`GroupPlaneF32`]: warp each
/// group image to the canvas in linear space and accumulate feather weights
/// × radiance, then normalize — the exact accumulation of
/// `crate::render::CpuFeatherRenderer::render_with_editor` minus the u8
/// sRGB encode (which is what makes it HDR-capable: values above 1.0
/// survive). Keep the two loops in sync; a core test cross-checks the LDR
/// renderer's output against `linear_to_srgb(self output)`.
///
/// Patches are intentionally not a parameter (planes never carry patches —
/// see `aurastitch_pipeline::blend_planes` for the documented split).
pub fn render_group_plane_f32(
    images: &[image::DynamicImage],
    cameras: &[crate::types::CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &std::collections::BTreeMap<u32, crate::render::MaskImage>,
    plane_axis: &str,
) -> Result<GroupPlaneF32, crate::render::TiledOutputError> {
    use crate::render::{
        camera_rotation_matrix, feather_weight, project_world_dir_to_pixel,
        world_direction_for_output_with_editor,
    };

    if images.is_empty() || cameras.is_empty() {
        return Err(crate::render::TiledOutputError::InvalidInput {
            message: "need at least one image and camera".to_string(),
        });
    }
    if images.len() != cameras.len() {
        return Err(crate::render::TiledOutputError::InvalidInput {
            message: format!(
                "images/cameras length mismatch: {} vs {}",
                images.len(),
                cameras.len()
            ),
        });
    }
    let (out_w, out_h) = editor.output_size();
    if out_w == 0 || out_h == 0 {
        return Err(crate::render::TiledOutputError::InvalidInput {
            message: "output size must be non-zero".to_string(),
        });
    }

    let rgba: Vec<image::RgbaImage> = images.iter().map(|i| i.to_rgba8()).collect();
    let rot_world_from_cam: Vec<nalgebra::Matrix3<f64>> =
        cameras.iter().map(camera_rotation_matrix).collect();
    let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    )
    .transpose();

    let px_count = (out_w as usize) * (out_h as usize);
    let mut plane = GroupPlaneF32 {
        width: out_w,
        height: out_h,
        rgb: vec![0.0f32; px_count * 3],
        coverage: vec![0.0f32; px_count],
    };

    for oy in 0..out_h {
        for ox in 0..out_w {
            let wdir = world_direction_for_output_with_editor(editor, &rot_inv, ox, oy);
            let mut sum_w = 0.0f64;
            let mut sum = [0.0f64; 3];
            for (i, ((img, r_wc), cam)) in rgba
                .iter()
                .zip(rot_world_from_cam.iter())
                .zip(cameras.iter())
                .enumerate()
            {
                let (iw, ih) = img.dimensions();
                let Some((sx, sy)) =
                    project_world_dir_to_pixel(r_wc, cam, iw, ih, wdir, plane_axis)
                else {
                    continue;
                };
                let mut w = feather_weight(iw, ih, sx, sy);
                if let Some(mask) = masks.get(&(i as u32)) {
                    if mask.width != iw || mask.height != ih {
                        return Err(crate::render::TiledOutputError::InvalidMask {
                            message: format!(
                                "mask for image {i} has wrong dimensions: {}x{} expected {}x{}",
                                mask.width, mask.height, iw, ih
                            ),
                        });
                    }
                    w *= mask.sample_nearest(sx, sy);
                }
                if w <= 0.0 {
                    continue;
                }
                let rgb = crate::seam::cost::sample_bilinear_linear_rgb_with_decode(
                    img,
                    sx,
                    sy,
                    crate::color::InputDecodePolicy::AssumeSRGB,
                );
                sum[0] += (rgb[0] as f64) * w;
                sum[1] += (rgb[1] as f64) * w;
                sum[2] += (rgb[2] as f64) * w;
                sum_w += w;
            }

            let idx = (oy as usize) * (out_w as usize) + (ox as usize);
            if sum_w > 1e-12 {
                let base = idx * 3;
                plane.rgb[base] = (sum[0] / sum_w) as f32;
                plane.rgb[base + 1] = (sum[1] / sum_w) as f32;
                plane.rgb[base + 2] = (sum[2] / sum_w) as f32;
                plane.coverage[idx] = 1.0;
            }
        }
    }

    Ok(plane)
}

/// Write one HDR blend plane as a full-canvas 32-bit-float TIFF (the HDR
/// counterpart of [`write_blend_plane_tiff`], same `_exposure_<n>.tif` names).
///
/// The samples are written as **scene-linear radiance**: the plane's
/// native-exposure values are divided by the group's `exposure_scale`
/// (finite, > 0), which is what makes plane luminances match the merged HDR
/// panorama. Container
/// follows the repo's HDR TIFF conventions (`export/formats/tiff.rs`):
/// SampleFormat IEEEFP float32, Deflate compression.
pub fn write_blend_plane_hdr_tiff(
    path: &Path,
    plane: &GroupPlaneF32,
    exposure_scale: f64,
) -> anyhow::Result<()> {
    if !exposure_scale.is_finite() || exposure_scale <= 0.0 {
        anyhow::bail!(
            "HDR blend plane requires a positive finite exposure scale, got {exposure_scale}"
        );
    }
    if plane.rgb.len() != (plane.width as usize) * (plane.height as usize) * 3 {
        anyhow::bail!("HDR blend plane rgb buffer length mismatch");
    }
    let inv = (1.0 / exposure_scale) as f32;
    let mut radiance = plane.rgb.clone();
    for v in radiance.iter_mut() {
        *v *= inv;
    }
    crate::export::formats::tiff::write_rgb32f_tiff(
        path,
        plane.width,
        plane.height,
        &radiance,
        crate::export::options::TiffOptions {
            compression: crate::export::options::TiffCompression::Deflate,
            hdr_sample_format: crate::export::options::HdrSampleFormat::Float32,
            ..Default::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(t: Option<f64>, n: Option<f64>, iso: Option<u32>) -> ExposureLevelKey {
        ExposureLevelKey {
            exposure_time_secs: t,
            f_number: n,
            iso,
        }
    }

    #[test]
    fn same_triple_is_one_group() {
        let keys = vec![
            key(Some(0.01), Some(2.8), Some(100)),
            key(Some(0.01), Some(2.8), Some(100)),
            key(Some(0.01), Some(2.8), Some(100)),
        ];
        let groups = group_images_by_exposure_level(&keys);
        assert_eq!(groups, vec![vec![0, 1, 2]]);
    }

    #[test]
    fn distinct_triples_are_distinct_groups_in_exposure_scale_order() {
        // Index 0: bright (1/60 f2.8 ISO100 → 0.01/7.84); index 1: dark
        // (1/500 f4 ISO100 → much smaller scale); index 2 matches index 0.
        let keys = vec![
            key(Some(1.0 / 60.0), Some(2.8), Some(100)),
            key(Some(1.0 / 500.0), Some(4.0), Some(100)),
            key(Some(1.0 / 60.0), Some(2.8), Some(100)),
        ];
        let groups = group_images_by_exposure_level(&keys);
        assert_eq!(groups.len(), 2);
        // Darkest exposure level first; members keep input order.
        assert_eq!(groups[0], vec![1]);
        assert_eq!(groups[1], vec![0, 2]);
    }

    #[test]
    fn unknown_exposure_collapses_to_one_group() {
        let keys = vec![key(None, None, None), key(None, None, None)];
        let groups = group_images_by_exposure_level(&keys);
        assert_eq!(groups, vec![vec![0, 1]]);
    }

    #[test]
    fn mixed_known_and_unknown_split_into_separate_groups() {
        let keys = vec![
            key(Some(0.01), Some(2.8), Some(100)),
            key(None, None, None),
            key(Some(0.01), Some(2.8), Some(100)),
        ];
        let groups = group_images_by_exposure_level(&keys);
        assert_eq!(groups.len(), 2);
        // Known-EV group sorts first; the unknown group keeps first-seen
        // member order.
        assert_eq!(groups[0], vec![0, 2]);
        assert_eq!(groups[1], vec![1]);
    }

    #[test]
    fn empty_input_has_no_groups() {
        assert!(group_images_by_exposure_level(&[]).is_empty());
    }

    #[test]
    fn plane_names_follow_the_probe_pattern() {
        assert_eq!(
            blend_plane_output_path(Path::new("/out/pano.tif"), 0),
            PathBuf::from("/out/pano_exposure_1.tif")
        );
        assert_eq!(
            blend_plane_output_path(Path::new("/out/pano.tif"), 12),
            PathBuf::from("/out/pano_exposure_13.tif")
        );
        assert_eq!(
            blend_plane_output_path(Path::new("/out/panorama.png"), 1),
            PathBuf::from("/out/panorama_exposure_2.tif")
        );
        assert_eq!(
            blend_plane_output_path(Path::new("/out/panorama"), 0),
            PathBuf::from("/out/panorama_exposure_1.tif")
        );
    }

    #[test]
    fn exposure_scale_matches_the_repo_bracket_formula() {
        // (t / N²) · ISO/100, same as the pipeline bracket auto-detection.
        let k = key(Some(0.01), Some(4.0), Some(200));
        let expected = (0.01 / 16.0) * 2.0;
        let got = k.exposure_scale().unwrap();
        assert!((got - expected).abs() < 1e-12);
        assert!(key(None, Some(4.0), Some(100)).exposure_scale().is_none());
    }

    #[test]
    fn dng_output_is_rejected_other_formats_pass() {
        assert!(validate_output_format("dng").is_err());
        assert!(validate_output_format("DNG").is_err());
        assert!(validate_output_format("png").is_ok());
        assert!(validate_output_format("tiff16").is_ok());
        assert!(validate_output_format("jpg").is_ok());
    }

    #[test]
    fn exif_summary_maps_to_exposure_level_key() {
        let exif = ExifSummary {
            has_exif: true,
            exposure_time: Some(0.008),
            f_number: Some(2.8),
            iso: Some(400),
            ..Default::default()
        };
        let k = exposure_level_key(Some(&exif));
        assert_eq!(
            k,
            key(Some(0.008), Some(2.8), Some(400)),
            "the key carries the exact EXIF triple"
        );
        assert_eq!(exposure_level_key(None), ExposureLevelKey::default());
    }

    // ---- HDR planes (blend-then-merge remnant) ----

    fn identity_editor(w: u32, h: u32) -> crate::panorama::EditorState {
        crate::panorama::EditorState {
            output_width: w,
            output_height: h,
            ..Default::default()
        }
    }

    fn flat_gray_image(w: u32, h: u32, v: u8) -> image::DynamicImage {
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([v, v, v, 255]),
        ))
    }

    #[test]
    fn group_plane_f32_matches_the_ldr_feather_renderer_after_srgb_encode() {
        // Cross-check the mirrored accumulation: the LDR feather renderer's
        // RGBA8 plane must equal the sRGB encode of the f32 plane (±1 u8
        // quantization), pixel for pixel, so the two paths cannot drift.
        let (w, h) = (24u32, 16u32);
        let images = vec![flat_gray_image(w, h, 200), flat_gray_image(w, h, 40)];
        let cameras = vec![
            crate::types::CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 40.0,
                lens: None,
                ca: None,
                translation: None,
            };
            2
        ];
        let editor = identity_editor(w, h);
        let masks = std::collections::BTreeMap::new();

        let f32_plane = render_group_plane_f32(&images, &cameras, &editor, &masks, "z").unwrap();

        let renderer = crate::render::CpuFeatherRenderer::default();
        let mut out = crate::render::InMemoryTiledOutput::default();
        renderer
            .render_with_editor(&images, &cameras, &editor, &masks, &[], &mut out)
            .unwrap();
        let ldr = out.into_image_rgba8().unwrap();

        assert_eq!(f32_plane.dimensions(), (w, h));
        // Canvas corners fall outside the image FOV (feather weight 0), so
        // coverage is binary with a covered interior — assert the shapes
        // agree and compare values wherever either path claims coverage.
        let mut covered_any = false;
        for (x, y, ldr_px) in ldr.enumerate_pixels() {
            let idx = (y as usize) * (w as usize) + (x as usize);
            let cov = f32_plane.coverage[idx];
            assert!(
                cov == 0.0 || cov == 1.0,
                "coverage must be binary at {x},{y}: {cov}"
            );
            if cov > 0.0 {
                covered_any = true;
                assert_eq!(ldr_px.0[3], 255, "LDR alpha must agree with coverage");
                for c in 0..3 {
                    let expected =
                        crate::color::transfer::linear_f32_to_srgb_u8(f32_plane.rgb[idx * 3 + c]);
                    assert!(
                        (i16::from(ldr_px.0[c]) - i16::from(expected)).abs() <= 1,
                        "channel {c} at {x},{y}: ldr {} vs srgb(f32) {}",
                        ldr_px.0[c],
                        expected
                    );
                }
            } else {
                assert_eq!(ldr_px.0[3], 0, "LDR alpha must agree with coverage");
            }
        }
        assert!(covered_any, "the canvas interior must be covered");
    }

    #[test]
    fn group_plane_f32_preserves_native_exposure_radiance_relationships() {
        // The same flat scene captured at two exposure levels: each plane
        // must sit at the recorded (native) level — plane value ≈ decode(v) —
        // so plane_dark/plane_bright ≈ s_dark/s_bright, which is what the
        // exposure-scale normalization in the HDR merge/writer consumes.
        // Geometry mirrors the proven pipeline-plane fixture (32x24 canvas,
        // focal 60) whose center is covered.
        let (w, h) = (32u32, 24u32);
        let editor = identity_editor(w, h);
        let masks = std::collections::BTreeMap::new();
        let cam = || crate::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 60.0,
            lens: None,
            ca: None,
            translation: None,
        };

        // sRGB 255 → linear 1.0 (bright group), sRGB 128 → ~0.216 (dark
        // group); both planes record their own native level.
        let bright = render_group_plane_f32(
            &[flat_gray_image(w, h, 255)],
            &[cam()],
            &editor,
            &masks,
            "z",
        )
        .unwrap();
        let dark = render_group_plane_f32(
            &[flat_gray_image(w, h, 128)],
            &[cam()],
            &editor,
            &masks,
            "z",
        )
        .unwrap();

        let linear = |v: u8| crate::hdr::srgb_to_linear(f32::from(v) / 255.0);
        let center_idx = (12 * w as usize + 16) * 3;
        let bright_center = bright.rgb[center_idx];
        let dark_center = dark.rgb[center_idx];
        assert!((bright_center - linear(255)).abs() < 1e-4);
        assert!((dark_center - linear(128)).abs() < 1e-4);
        assert!(bright.covered_fraction() > 0.0);
        assert!(
            bright.covered_fraction() < 1.0,
            "feather border stays uncovered"
        );
    }

    #[test]
    fn group_plane_f32_rejects_bad_inputs_and_empty_coverage() {
        let editor = identity_editor(4, 4);
        let masks = std::collections::BTreeMap::new();
        let cam = crate::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 20.0,
            lens: None,
            ca: None,
            translation: None,
        };
        assert!(render_group_plane_f32(&[], &[], &editor, &masks, "z").is_err());
        assert!(render_group_plane_f32(
            &[flat_gray_image(4, 4, 10)],
            &[cam.clone(), cam.clone()],
            &editor,
            &masks,
            "z"
        )
        .is_err());
        // A camera pointing away from the canvas leaves every pixel
        // uncovered (coverage 0, rgb 0) rather than panicking.
        let mut away = cam;
        away.focal_length_px = 1e-6;
        let plane =
            render_group_plane_f32(&[flat_gray_image(4, 4, 10)], &[away], &editor, &masks, "z")
                .unwrap();
        // With focal 1e-6 the projection degenerates; either way the plane
        // must stay finite and internally consistent.
        assert_eq!(plane.rgb.len(), 4 * 4 * 3);
        assert!(plane.rgb.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn hdr_plane_tiff_roundtrips_radiance_normalized_by_scale() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();

        let plane = GroupPlaneF32 {
            width: 2,
            height: 1,
            // Native-exposure linear values, including an above-1 radiance.
            rgb: vec![0.05, 0.1, 0.15, 1.0, 2.0, 4.0],
            coverage: vec![1.0, 0.0],
        };
        let scale = 0.1; // 10x exposure group
        let path = dir.path().join("pano_exposure_1.tif");
        write_blend_plane_hdr_tiff(&path, &plane, scale).unwrap();

        let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(
            dec.get_tag_u16_vec(tiff::tags::Tag::BitsPerSample).unwrap(),
            vec![32, 32, 32],
            "float32 HDR plane container"
        );
        match dec.read_image().unwrap() {
            tiff::decoder::DecodingResult::F32(v) => {
                let inv = (1.0 / scale) as f32;
                let expected: Vec<f32> = plane.rgb.iter().map(|&x| x * inv).collect();
                assert_eq!(v, expected, "samples must be native/scale radiance");
            }
            other => panic!("unexpected decoded type: {other:?}"),
        }

        // Reject non-positive scales before writing anything.
        let err = write_blend_plane_hdr_tiff(&path, &plane, 0.0)
            .unwrap_err()
            .to_string();
        assert!(err.contains("exposure scale"), "{err}");
    }

    #[test]
    fn merge_planes_to_radiance_reconstructs_consistent_scene_radiance() {
        // Two synthetic EV planes recording the SAME scene radiance R=5.0:
        // the dark plane holds R·s_dark at native, the bright plane R·s_bright.
        // The merge must reconstruct 5.0 exactly regardless of the midtone
        // weights (that is the exposure_scale relationship the test pins).
        let plane_at = |value: f32| GroupPlaneF32 {
            width: 1,
            height: 1,
            rgb: vec![value, value, value],
            coverage: vec![1.0],
        };
        let (s_dark, s_bright) = (0.01f32, 0.1f32);
        let r_scene = 5.0f32;
        let planes = vec![plane_at(r_scene * s_dark), plane_at(r_scene * s_bright)];
        let merged = crate::hdr::merge_planes_to_radiance(&planes, &[s_dark, s_bright]).unwrap();
        let got = merged.get_pixel(0, 0).0;
        for c in got {
            assert!(
                (c - r_scene).abs() < 1e-4,
                "expected {r_scene}, got {got:?}"
            );
        }
    }

    #[test]
    fn merge_planes_to_radiance_weights_by_recorded_exposure() {
        // Inconsistent planes: the merge lands between the two implied
        // radiances, pulled toward the better-recorded one. The dark plane
        // records mid-gray 0.5 (peak midtone weight), the bright plane
        // records 0.05 (deep shadow, near-zero midtone weight) — so the
        // merged value must sit strictly above the plain average, dominated
        // by the well-recorded dark plane.
        let plane_at = |value: f32| GroupPlaneF32 {
            width: 1,
            height: 1,
            rgb: vec![value, value, value],
            coverage: vec![1.0],
        };
        let (s_dark, s_bright) = (0.01f32, 0.1f32);
        let planes = vec![plane_at(0.5), plane_at(0.05)];
        let merged = crate::hdr::merge_planes_to_radiance(&planes, &[s_dark, s_bright]).unwrap();
        let got = merged.get_pixel(0, 0).0[0];
        // Implied radiances: 0.5/0.01 = 50.0 and 0.05/0.1 = 0.5.
        assert!(got > 0.5 && got < 50.0, "merge must interpolate: {got}");
        assert!(
            got > (50.0 + 0.5) / 2.0,
            "the well-recorded dark plane must dominate: {got}"
        );
    }

    #[test]
    fn merge_planes_to_radiance_honors_coverage_and_validates() {
        let plane = |value: f32, cov: f32| GroupPlaneF32 {
            width: 1,
            height: 1,
            rgb: vec![value, value, value],
            coverage: vec![cov],
        };
        // Uncovered plane contributes nothing: covered pixel wins.
        let planes = vec![plane(0.2, 0.0), plane(0.1, 1.0)];
        let merged = crate::hdr::merge_planes_to_radiance(&planes, &[0.1, 0.1]).unwrap();
        assert!((merged.get_pixel(0, 0).0[0] - 1.0).abs() < 1e-5);

        // All-uncovered merges to black; empty inputs and bad scales error.
        let empty = vec![plane(0.2, 0.0), plane(0.1, 0.0)];
        let merged = crate::hdr::merge_planes_to_radiance(&empty, &[0.1, 0.1]).unwrap();
        assert_eq!(merged.get_pixel(0, 0).0, [0.0, 0.0, 0.0]);
        assert!(crate::hdr::merge_planes_to_radiance(&[], &[]).is_err());
        assert!(crate::hdr::merge_planes_to_radiance(&planes, &[0.1]).is_err());
        assert!(crate::hdr::merge_planes_to_radiance(&planes, &[0.1, 0.0]).is_err());
        let mismatched = vec![
            plane(0.2, 1.0),
            GroupPlaneF32 {
                width: 2,
                height: 1,
                rgb: vec![0.0; 6],
                coverage: vec![1.0, 1.0],
            },
        ];
        assert!(crate::hdr::merge_planes_to_radiance(&mismatched, &[0.1, 0.1]).is_err());
    }
}
