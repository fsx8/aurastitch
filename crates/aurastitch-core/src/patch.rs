use crate::panorama::CropRect;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Patch {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub region: CropRect,
    /// Optional mask for the patch. Coordinates are relative to `region`.
    /// 0 = no patch, 255 = full patch.
    #[serde(default)]
    pub mask: Option<crate::render::MaskImage>,
    pub source: PatchSource,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    #[serde(default = "default_feather")]
    pub feather: f32,
    /// Higher priority patches are rendered on top.
    #[serde(default)]
    pub priority: i32,
}

fn default_true() -> bool {
    true
}

fn default_opacity() -> f32 {
    1.0
}

fn default_feather() -> f32 {
    10.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
// Windows PathBuf is larger. Keep the public patch variant's field types.
#[cfg_attr(windows, allow(clippy::large_enum_variant))]
pub enum PatchSource {
    /// Copy content from a specific input image.
    Image {
        image_id: u32,
        /// If false, ignore the camera translation (disable viewpoint correction) when sampling.
        #[serde(default)]
        viewpoint_correction: bool,
    },
    /// Copy content from another part of the panorama.
    Clone {
        /// Center of the source region in world coordinates (yaw, pitch in degrees).
        source_yaw_deg: f64,
        source_pitch_deg: f64,
        /// (Internal) cached image ID to sample from.
        ///
        /// This is a runtime hint only; we do not persist it in the project file because image
        /// indices can change (e.g. HDR bracket merging) and would go stale.
        #[serde(default, skip_serializing, skip_deserializing)]
        clone_image_id: Option<u32>,
    },

    /// Apply pixels from an external raster layer already expressed in output space.
    ///
    /// This is the core mechanism for round-trip layered workflows: users can edit exported
    /// warped layers in an external editor, then reimport them as non-destructive patches.
    ExternalLayer {
        /// RGB(A) layer asset path (typically project-relative).
        rgb_path: PathBuf,
        /// Optional separate alpha asset path (typically project-relative).
        #[serde(default)]
        alpha_path: Option<PathBuf>,
        /// Pixel encoding: "srgb" or "linear".
        #[serde(default = "default_external_encoding")]
        encoding: String,

        /// Scale mapping from output pixels to this layer's pixels.
        ///
        /// Example: an export created with `--downscale 2` should set `scale_den=2` (num=1).
        #[serde(default = "default_one")]
        scale_num: u32,
        #[serde(default = "default_one")]
        scale_den: u32,

        /// Optional content hashes for cache keys / audit.
        #[serde(default)]
        rgb_content_hash: Option<String>,
        #[serde(default)]
        alpha_content_hash: Option<String>,
        #[serde(default = "default_hash_algorithm")]
        hash_algorithm: String,
        #[serde(default)]
        hash_mtime: Option<u64>,

        /// Runtime-only resolved paths (absolute).
        #[serde(default, skip_serializing, skip_deserializing)]
        resolved_rgb_path: Option<PathBuf>,
        #[serde(default, skip_serializing, skip_deserializing)]
        resolved_alpha_path: Option<PathBuf>,
    },
}

fn default_external_encoding() -> String {
    "srgb".to_string()
}

fn default_one() -> u32 {
    1
}

fn default_hash_algorithm() -> String {
    "sha256-first-1mb".to_string()
}

impl Patch {
    pub fn new(id: String, name: String, region: CropRect, source: PatchSource) -> Self {
        Self {
            id,
            name,
            enabled: true,
            region,
            mask: None,
            source,
            opacity: 1.0,
            feather: 10.0,
            priority: 0,
        }
    }
}

pub struct PatchContext<'a> {
    /// Wide-precision sources; sampled decode-first to scene-linear RGB.
    pub images: &'a [crate::sample::SampleImage<'a>],
    pub cameras: &'a [crate::types::CameraPose],
    pub localwarp: Option<&'a crate::localwarp::LocalWarpSet>,
    pub editor: &'a crate::panorama::EditorState,
    pub color_policy: crate::color::ColorPolicy,
    pub vignetting: Option<&'a crate::photometric::vignetting::VignettingResult>,
    pub gains: &'a [crate::photometric::exposure::ImageGain],
    pub plane_axis: &'a str,

    /// Optional external layer pixel buffers keyed by patch id.
    pub external_layers: Option<&'a BTreeMap<String, ExternalLayerImage>>,
}

#[derive(Debug, Clone)]
pub struct ExternalLayerImage {
    pub width: u32,
    pub height: u32,
    pub scale_num: u32,
    pub scale_den: u32,
    pub encoding: crate::color::OutputEncoding,
    pub pixels: ExternalLayerPixels,
}

#[derive(Debug, Clone)]
pub enum ExternalLayerPixels {
    Rgba8(Vec<u8>),    // w*h*4
    Rgba16(Vec<u16>),  // w*h*4
    RgbaF32(Vec<f32>), // w*h*4 (scene-linear)
}

impl ExternalLayerImage {
    fn sample_linear_rgba_nearest(&self, x_out: u32, y_out: u32) -> Option<([f32; 3], f32)> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let den = self.scale_den.max(1);
        let num = self.scale_num.max(1);
        let sx = (x_out as u64)
            .saturating_mul(num as u64)
            .checked_div(den as u64)? as u32;
        let sy = (y_out as u64)
            .saturating_mul(num as u64)
            .checked_div(den as u64)? as u32;
        if sx >= self.width || sy >= self.height {
            return None;
        }
        let idx = ((sy as usize) * (self.width as usize) + (sx as usize)) * 4;
        match &self.pixels {
            ExternalLayerPixels::Rgba8(v) => {
                if idx + 3 >= v.len() {
                    return None;
                }
                let (r, g, b, a) = (v[idx], v[idx + 1], v[idx + 2], v[idx + 3]);
                let rgb = match self.encoding {
                    crate::color::OutputEncoding::SRGB => [
                        crate::color::transfer::srgb_u8_to_linear_f32(r),
                        crate::color::transfer::srgb_u8_to_linear_f32(g),
                        crate::color::transfer::srgb_u8_to_linear_f32(b),
                    ],
                    crate::color::OutputEncoding::Linear => {
                        [(r as f32) / 255.0, (g as f32) / 255.0, (b as f32) / 255.0]
                    }
                };
                let alpha = (a as f32) / 255.0;
                Some((rgb, alpha))
            }
            ExternalLayerPixels::Rgba16(v) => {
                if idx + 3 >= v.len() {
                    return None;
                }
                let (r, g, b, a) = (v[idx], v[idx + 1], v[idx + 2], v[idx + 3]);
                let rgb = match self.encoding {
                    crate::color::OutputEncoding::SRGB => [
                        crate::color::transfer::srgb_u16_to_linear_f32(r),
                        crate::color::transfer::srgb_u16_to_linear_f32(g),
                        crate::color::transfer::srgb_u16_to_linear_f32(b),
                    ],
                    crate::color::OutputEncoding::Linear => [
                        crate::color::transfer::linear_u16_to_linear_f32(r),
                        crate::color::transfer::linear_u16_to_linear_f32(g),
                        crate::color::transfer::linear_u16_to_linear_f32(b),
                    ],
                };
                let alpha = crate::color::transfer::linear_u16_to_linear_f32(a);
                Some((rgb, alpha))
            }
            ExternalLayerPixels::RgbaF32(v) => {
                if idx + 3 >= v.len() {
                    return None;
                }
                let (r, g, b, a) = (v[idx], v[idx + 1], v[idx + 2], v[idx + 3]);
                let rgb = match self.encoding {
                    crate::color::OutputEncoding::SRGB => {
                        // Float external layers are uncommon; support them for completeness.
                        [
                            crate::color::transfer::srgb_f32_to_linear_f32(r),
                            crate::color::transfer::srgb_f32_to_linear_f32(g),
                            crate::color::transfer::srgb_f32_to_linear_f32(b),
                        ]
                    }
                    crate::color::OutputEncoding::Linear => [r, g, b],
                };
                Some((rgb, a))
            }
        }
    }
}

pub fn load_external_layer_image(
    rgb_path: &Path,
    alpha_path: Option<&Path>,
    encoding: crate::color::OutputEncoding,
    scale_num: u32,
    scale_den: u32,
) -> anyhow::Result<ExternalLayerImage> {
    use anyhow::Context as _;
    use image::GenericImageView as _;

    fn maybe_load_tiff_float_rgba_f32(path: &Path) -> anyhow::Result<Option<(u32, u32, Vec<f32>)>> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "tif" && ext != "tiff" && ext != "dng" {
            return Ok(None);
        }
        let mut dec = match tiff::decoder::Decoder::new(std::fs::File::open(path)?) {
            Ok(d) => d,
            Err(_) => return Ok(None),
        };
        let (w, h) = dec.dimensions()?;
        if w == 0 || h == 0 {
            anyhow::bail!("external layer image has invalid dimensions: {}x{}", w, h);
        }
        let ct = dec.colortype().ok();
        let img = dec.read_image()?;

        let spp = match ct {
            Some(tiff::ColorType::RGB(_)) => 3usize,
            Some(tiff::ColorType::RGBA(_)) => 4usize,
            Some(tiff::ColorType::Gray(_)) => 1usize,
            Some(tiff::ColorType::GrayA(_)) => 2usize,
            _ => {
                // Best-effort fallback: infer from buffer length.
                0usize
            }
        };

        let to_rgba = |samples: usize,
                       src_len: usize,
                       get: &dyn Fn(usize) -> f32|
         -> anyhow::Result<Vec<f32>> {
            let px = (w as usize) * (h as usize);
            let samples = if samples == 0 {
                if src_len == px {
                    1
                } else if src_len == px * 2 {
                    2
                } else if src_len == px * 3 {
                    3
                } else if src_len == px * 4 {
                    4
                } else {
                    anyhow::bail!(
                        "unexpected TIFF float buffer length {} for {}x{}",
                        src_len,
                        w,
                        h
                    );
                }
            } else {
                samples
            };
            let mut out = vec![0.0f32; px * 4];
            for p in 0..px {
                match samples {
                    1 => {
                        let v = get(p);
                        out[p * 4] = v;
                        out[p * 4 + 1] = v;
                        out[p * 4 + 2] = v;
                        out[p * 4 + 3] = 1.0;
                    }
                    2 => {
                        let v = get(p * 2);
                        let a = get(p * 2 + 1);
                        out[p * 4] = v;
                        out[p * 4 + 1] = v;
                        out[p * 4 + 2] = v;
                        out[p * 4 + 3] = a;
                    }
                    3 => {
                        out[p * 4] = get(p * 3);
                        out[p * 4 + 1] = get(p * 3 + 1);
                        out[p * 4 + 2] = get(p * 3 + 2);
                        out[p * 4 + 3] = 1.0;
                    }
                    4 => {
                        out[p * 4] = get(p * 4);
                        out[p * 4 + 1] = get(p * 4 + 1);
                        out[p * 4 + 2] = get(p * 4 + 2);
                        out[p * 4 + 3] = get(p * 4 + 3);
                    }
                    other => anyhow::bail!("unsupported TIFF float samples_per_pixel={other}"),
                }
            }
            Ok(out)
        };

        match img {
            tiff::decoder::DecodingResult::F32(v) => {
                let rgba = to_rgba(spp, v.len(), &|i| v[i])?;
                Ok(Some((w, h, rgba)))
            }
            tiff::decoder::DecodingResult::F16(v) => {
                let rgba = to_rgba(spp, v.len(), &|i| f32::from(v[i]))?;
                Ok(Some((w, h, rgba)))
            }
            _ => Ok(None),
        }
    }

    fn maybe_load_tiff_float_alpha_f32(
        path: &Path,
        w: u32,
        h: u32,
    ) -> anyhow::Result<Option<Vec<f32>>> {
        let Some((aw, ah, rgba)) = maybe_load_tiff_float_rgba_f32(path)? else {
            return Ok(None);
        };
        if (aw, ah) != (w, h) {
            anyhow::bail!(
                "external alpha dimensions {}x{} do not match rgb {}x{}",
                aw,
                ah,
                w,
                h
            );
        }
        let px = (w as usize) * (h as usize);
        anyhow::ensure!(rgba.len() == px * 4, "unexpected alpha rgba buffer length");
        let mut a = vec![0.0f32; px];
        for p in 0..px {
            a[p] = rgba[p * 4];
        }
        Ok(Some(a))
    }

    fn load_dyn(p: &Path) -> anyhow::Result<image::DynamicImage> {
        crate::input::load_image(p).with_context(|| format!("decode {}", p.display()))
    }

    if let Some((w, h, mut rgba)) = maybe_load_tiff_float_rgba_f32(rgb_path)
        .with_context(|| format!("decode {}", rgb_path.display()))?
    {
        if let Some(ap) = alpha_path {
            if let Some(a) = maybe_load_tiff_float_alpha_f32(ap, w, h)
                .with_context(|| format!("decode {}", ap.display()))?
            {
                for p in 0..(w as usize) * (h as usize) {
                    rgba[p * 4 + 3] = a[p];
                }
            } else {
                // Allow 8/16-bit alpha alongside float RGB.
                let a_img = load_dyn(ap)?;
                if a_img.dimensions() != (w, h) {
                    anyhow::bail!(
                        "external alpha dimensions {}x{} do not match rgb {}x{}",
                        a_img.width(),
                        a_img.height(),
                        w,
                        h
                    );
                }
                if matches!(
                    a_img.color(),
                    image::ColorType::Rgb16
                        | image::ColorType::Rgba16
                        | image::ColorType::La16
                        | image::ColorType::L16
                ) {
                    let a_raw = a_img.to_luma16().into_raw();
                    for p in 0..(w as usize) * (h as usize) {
                        rgba[p * 4 + 3] = (a_raw[p] as f32) / 65535.0;
                    }
                } else {
                    let a_raw = a_img.to_luma8().into_raw();
                    for p in 0..(w as usize) * (h as usize) {
                        rgba[p * 4 + 3] = (a_raw[p] as f32) / 255.0;
                    }
                }
            }
        }
        return Ok(ExternalLayerImage {
            width: w,
            height: h,
            scale_num: scale_num.max(1),
            scale_den: scale_den.max(1),
            encoding,
            pixels: ExternalLayerPixels::RgbaF32(rgba),
        });
    }

    let rgb_img = load_dyn(rgb_path)?;
    let (w, h) = rgb_img.dimensions();
    if w == 0 || h == 0 {
        anyhow::bail!("external layer image has invalid dimensions: {}x{}", w, h);
    }

    // Decide storage depth based on the RGB asset.
    let rgb_is_16 = matches!(
        rgb_img.color(),
        image::ColorType::Rgb16
            | image::ColorType::Rgba16
            | image::ColorType::La16
            | image::ColorType::L16
    );

    if rgb_is_16 {
        let mut rgba = rgb_img.to_rgba16().into_raw();
        if let Some(ap) = alpha_path {
            let a_img = load_dyn(ap)?;
            if a_img.dimensions() != (w, h) {
                anyhow::bail!(
                    "external alpha dimensions {}x{} do not match rgb {}x{}",
                    a_img.width(),
                    a_img.height(),
                    w,
                    h
                );
            }
            let a_is_16 = matches!(
                a_img.color(),
                image::ColorType::Rgb16
                    | image::ColorType::Rgba16
                    | image::ColorType::La16
                    | image::ColorType::L16
            );
            if !a_is_16 {
                anyhow::bail!("external alpha is not 16-bit; expected 16-bit to match rgb");
            }
            let a = a_img.to_luma16();
            let a_raw = a.into_raw();
            if a_raw.len() != (w as usize) * (h as usize) {
                anyhow::bail!("external alpha buffer size mismatch");
            }
            for i in 0..(w as usize) * (h as usize) {
                rgba[i * 4 + 3] = a_raw[i];
            }
        }
        Ok(ExternalLayerImage {
            width: w,
            height: h,
            scale_num: scale_num.max(1),
            scale_den: scale_den.max(1),
            encoding,
            pixels: ExternalLayerPixels::Rgba16(rgba),
        })
    } else {
        let mut rgba = rgb_img.to_rgba8().into_raw();
        if let Some(ap) = alpha_path {
            let a_img = load_dyn(ap)?;
            if a_img.dimensions() != (w, h) {
                anyhow::bail!(
                    "external alpha dimensions {}x{} do not match rgb {}x{}",
                    a_img.width(),
                    a_img.height(),
                    w,
                    h
                );
            }
            let a_is_8 = matches!(
                a_img.color(),
                image::ColorType::Rgb8
                    | image::ColorType::Rgba8
                    | image::ColorType::La8
                    | image::ColorType::L8
            );
            if !a_is_8 {
                anyhow::bail!("external alpha is not 8-bit; expected 8-bit to match rgb");
            }
            let a = a_img.to_luma8();
            let a_raw = a.into_raw();
            if a_raw.len() != (w as usize) * (h as usize) {
                anyhow::bail!("external alpha buffer size mismatch");
            }
            for i in 0..(w as usize) * (h as usize) {
                rgba[i * 4 + 3] = a_raw[i];
            }
        }
        Ok(ExternalLayerImage {
            width: w,
            height: h,
            scale_num: scale_num.max(1),
            scale_den: scale_den.max(1),
            encoding,
            pixels: ExternalLayerPixels::Rgba8(rgba),
        })
    }
}

pub fn preload_external_layers_for_patches(
    patches: &[Patch],
) -> anyhow::Result<BTreeMap<String, ExternalLayerImage>> {
    use anyhow::Context as _;
    let mut out: BTreeMap<String, ExternalLayerImage> = BTreeMap::new();
    for p in patches {
        let PatchSource::ExternalLayer {
            rgb_path,
            alpha_path,
            encoding,
            scale_num,
            scale_den,
            resolved_rgb_path,
            resolved_alpha_path,
            ..
        } = &p.source
        else {
            continue;
        };

        let rgb_abs: PathBuf = if let Some(r) = resolved_rgb_path.as_ref() {
            r.clone()
        } else if rgb_path.is_absolute() {
            rgb_path.clone()
        } else {
            anyhow::bail!(
                "external layer patch '{}' has relative rgb_path '{}' with no resolved path; callers must resolve project-relative assets",
                p.id,
                rgb_path.display()
            );
        };
        let alpha_abs: Option<PathBuf> = if let Some(ap) = alpha_path.as_ref() {
            Some(if let Some(r) = resolved_alpha_path.as_ref() {
                r.clone()
            } else if ap.is_absolute() {
                ap.clone()
            } else {
                anyhow::bail!(
                    "external layer patch '{}' has relative alpha_path '{}' with no resolved path; callers must resolve project-relative assets",
                    p.id,
                    ap.display()
                );
            })
        } else {
            None
        };

        let enc = crate::color::ColorPolicy::output_from_str(encoding.as_str());
        let layer =
            load_external_layer_image(&rgb_abs, alpha_abs.as_deref(), enc, *scale_num, *scale_den)
                .with_context(|| format!("load external patch layer for patch_id={}", p.id))?;

        out.insert(p.id.clone(), layer);
    }
    Ok(out)
}

pub fn apply_patches_to_tile(
    ctx: &PatchContext,
    patches: &[Patch],
    x0: u32,
    y0: u32,
    tw: u32,
    th: u32,
    rgba_linear: &mut [f32],
) -> anyhow::Result<()> {
    if patches.is_empty() || tw == 0 || th == 0 {
        return Ok(());
    }
    let expected_dst = (tw as usize)
        .checked_mul(th as usize)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("patch tile size overflow"))?;
    if rgba_linear.len() != expected_dst {
        anyhow::bail!(
            "patch destination buffer size mismatch: expected {} floats got {}",
            expected_dst,
            rgba_linear.len()
        );
    }

    let mut sorted: Vec<&Patch> = patches.iter().collect();
    sorted.sort_by_key(|p| p.priority);

    let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        ctx.editor.global_yaw_deg,
        ctx.editor.global_pitch_deg,
        ctx.editor.global_roll_deg,
    )
    .transpose();

    let (off_x, off_y) = ctx.editor.crop_offset();
    let tile_base_x0 = x0.saturating_add(off_x);
    let tile_base_y0 = y0.saturating_add(off_y);
    let tile_base_x1 = tile_base_x0.saturating_add(tw);
    let tile_base_y1 = tile_base_y0.saturating_add(th);

    for patch in sorted {
        if !patch.enabled || !patch.opacity.is_finite() || patch.opacity <= 0.0 {
            continue;
        }
        if let Some(mask) = &patch.mask {
            let expected = (mask.width as usize)
                .checked_mul(mask.height as usize)
                .and_then(|v| v.checked_mul(3))
                .ok_or_else(|| anyhow::anyhow!("patch '{}' mask size overflow", patch.id))?;
            if mask.values.len() != expected {
                anyhow::bail!(
                    "patch '{}' mask buffer size mismatch: expected {} bytes got {}",
                    patch.id,
                    expected,
                    mask.values.len()
                );
            }
        }
        if patch.region.is_empty() {
            continue;
        }

        // Patch regions are stored in base output coordinates.
        let p_rect = patch.region;

        // Compute overlap in base output coordinates.
        let p_x1 = p_rect.x.saturating_add(p_rect.width);
        let p_y1 = p_rect.y.saturating_add(p_rect.height);
        let intersect_x0 = tile_base_x0.max(p_rect.x);
        let intersect_y0 = tile_base_y0.max(p_rect.y);
        let intersect_x1 = tile_base_x1.min(p_x1);
        let intersect_y1 = tile_base_y1.min(p_y1);

        if intersect_x0 >= intersect_x1 || intersect_y0 >= intersect_y1 {
            continue;
        }

        // Precompute any clone-patch constants.
        let mut clone_best_image_id: Option<u32> = None;
        let mut clone_source_center_wdir: Option<nalgebra::Vector3<f64>> = None;
        let mut clone_target_center_out: Option<(f64, f64)> = None;
        if let PatchSource::Clone {
            source_yaw_deg,
            source_pitch_deg,
            ..
        } = &patch.source
        {
            let v = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
                *source_yaw_deg,
                *source_pitch_deg,
                0.0,
            ) * nalgebra::Vector3::new(0.0, 0.0, 1.0);
            clone_source_center_wdir = Some(v);
            clone_best_image_id = best_image_for_world_dir(ctx, v);

            let target_center_base_x = (p_rect.x as f64) + (p_rect.width as f64 - 1.0) * 0.5;
            let target_center_base_y = (p_rect.y as f64) + (p_rect.height as f64 - 1.0) * 0.5;
            let target_center_out_x = target_center_base_x - (off_x as f64);
            let target_center_out_y = target_center_base_y - (off_y as f64);
            clone_target_center_out = Some((target_center_out_x, target_center_out_y));
        }

        for y_base in intersect_y0..intersect_y1 {
            for x_base in intersect_x0..intersect_x1 {
                // Convert base coordinate to output coordinate for indexing within this tile.
                let x_out = x_base.saturating_sub(off_x);
                let y_out = y_base.saturating_sub(off_y);
                let tx = x_out - x0;
                let ty = y_out - y0;
                let pixel_idx = ((ty as usize) * (tw as usize) + (tx as usize)) * 4;

                let patch_sample: Option<([f32; 3], f32)> = match &patch.source {
                    PatchSource::Image {
                        image_id,
                        viewpoint_correction,
                    } => {
                        let (sx_out, sy_out) = displaced_output_xy_for_image(
                            ctx.localwarp,
                            *image_id,
                            x_out as f64,
                            y_out as f64,
                        );
                        let wdir = crate::render::world_direction_for_output_with_editor_f64(
                            ctx.editor, &rot_inv, sx_out, sy_out,
                        );
                        sample_image_patch(
                            ctx,
                            *image_id,
                            *viewpoint_correction,
                            [wdir.x, wdir.y, wdir.z],
                        )
                    }
                    PatchSource::Clone { .. } => sample_clone_patch(
                        ctx,
                        p_rect,
                        clone_best_image_id,
                        clone_source_center_wdir,
                        clone_target_center_out,
                        x_out as f64,
                        y_out as f64,
                        &rot_inv,
                    ),
                    PatchSource::ExternalLayer { .. } => {
                        let Some(map) = ctx.external_layers else {
                            return Err(anyhow::anyhow!(
                                "external layer patch '{}' was not preloaded",
                                patch.id
                            ));
                        };
                        let Some(layer) = map.get(&patch.id) else {
                            return Err(anyhow::anyhow!(
                                "external layer patch '{}' missing from preload map",
                                patch.id
                            ));
                        };
                        // External layers are defined in patch-local output space.
                        let origin_out_x = p_rect.x.saturating_sub(off_x);
                        let origin_out_y = p_rect.y.saturating_sub(off_y);
                        let lx = x_out.saturating_sub(origin_out_x);
                        let ly = y_out.saturating_sub(origin_out_y);
                        layer.sample_linear_rgba_nearest(lx, ly)
                    }
                };

                if let Some((rgb, src_alpha)) = patch_sample {
                    let mut weight = (patch.opacity as f64).clamp(0.0, 1.0);
                    if !weight.is_finite() || weight <= 0.0 {
                        continue;
                    }

                    // Apply source alpha (for external layers).
                    let src_alpha = (src_alpha as f64).clamp(0.0, 1.0);
                    if !src_alpha.is_finite() || src_alpha <= 0.0 {
                        continue;
                    }
                    weight *= src_alpha;

                    // Apply feather from edge of patch region.
                    if patch.feather > 0.0 {
                        let dx = (x_base as f64 - p_rect.x as f64)
                            .min(p_rect.x as f64 + p_rect.width as f64 - 1.0 - x_base as f64);
                        let dy = (y_base as f64 - p_rect.y as f64)
                            .min(p_rect.y as f64 + p_rect.height as f64 - 1.0 - y_base as f64);
                        let d = dx.min(dy);
                        if d < patch.feather as f64 {
                            weight *= d / (patch.feather as f64);
                        }
                    }

                    // Apply patch mask if present.
                    if let Some(mask) = &patch.mask {
                        let pw = (p_rect.width as f64).max(1.0);
                        let ph = (p_rect.height as f64).max(1.0);
                        let mx = (x_base as f64 - p_rect.x as f64) * (mask.width as f64 / pw);
                        let my = (y_base as f64 - p_rect.y as f64) * (mask.height as f64 / ph);
                        // For patches, we use Red channel as a direct inclusion weight.
                        weight *= mask.sample_red_weight_nearest(mx, my);
                    }

                    if !weight.is_finite() || weight <= 0.0 {
                        continue;
                    }
                    let w = (weight as f32).clamp(0.0, 1.0);
                    // Straight-alpha "over" (the previous
                    // `c = c_dst*(1-w) + c_src*w` mix ignored the destination
                    // alpha, so a feathered/partly-opaque patch over
                    // uncovered canvas produced the premultiplied-looking
                    // `c = w*c_src` with `a = w` — a dark fringe on
                    // transparent output). With `w` the effective source
                    // alpha (opacity × source alpha × feather × mask, applied
                    // above):
                    //   a_out = w + a_dst*(1-w)
                    //   c_out = (c_src*w + c_dst*a_dst*(1-w)) / a_out
                    // which is the correct straight-alpha over and reduces
                    // EXACTLY to the old mix wherever the destination is
                    // opaque (a_dst = 1 → a_out = 1, c_out = c_src*w +
                    // c_dst*(1-w)) — fully-covered pixels are byte-identical.
                    let a_dst = rgba_linear[pixel_idx + 3];
                    let a_out = w + a_dst * (1.0 - w);
                    if a_out <= 0.0 {
                        // Unreachable (w > 0 above), but the guard keeps the
                        // division defined for any future caller.
                        continue;
                    }
                    let dst_keep = a_dst * (1.0 - w);
                    rgba_linear[pixel_idx] =
                        (rgb[0] * w + rgba_linear[pixel_idx] * dst_keep) / a_out;
                    rgba_linear[pixel_idx + 1] =
                        (rgb[1] * w + rgba_linear[pixel_idx + 1] * dst_keep) / a_out;
                    rgba_linear[pixel_idx + 2] =
                        (rgb[2] * w + rgba_linear[pixel_idx + 2] * dst_keep) / a_out;
                    rgba_linear[pixel_idx + 3] = a_out;
                }
            }
        }
    }

    Ok(())
}

fn displaced_output_xy_for_image(
    localwarp: Option<&crate::localwarp::LocalWarpSet>,
    image_id: u32,
    x_out: f64,
    y_out: f64,
) -> (f64, f64) {
    let Some(lw) = localwarp else {
        return (x_out, y_out);
    };
    let Some(mesh) = lw.get(image_id) else {
        return (x_out, y_out);
    };
    let (dx, dy) = mesh.disp_at(x_out, y_out);
    (x_out + dx, y_out + dy)
}

fn best_image_for_world_dir(ctx: &PatchContext, wdir: nalgebra::Vector3<f64>) -> Option<u32> {
    let mut best_i = None;
    let mut max_w = -1.0;
    for i in 0..ctx.images.len() {
        let cam = &ctx.cameras[i];
        let img = &ctx.images[i];
        let (iw, ih) = img.dimensions();
        let r_wc = crate::render::camera_rotation_matrix(cam);
        if let Some((sx, sy)) =
            crate::render::project_world_dir_to_pixel(&r_wc, cam, iw, ih, wdir, ctx.plane_axis)
        {
            if sx >= 0.0
                && sy >= 0.0
                && sx <= (iw.saturating_sub(1)) as f64
                && sy <= (ih.saturating_sub(1)) as f64
            {
                let w = crate::render::feather_weight(iw, ih, sx, sy);
                if w > max_w {
                    max_w = w;
                    best_i = Some(i as u32);
                }
            }
        }
    }
    best_i
}

fn sample_image_patch(
    ctx: &PatchContext,
    image_id: u32,
    viewpoint_correction: bool,
    wdir: [f64; 3],
) -> Option<([f32; 3], f32)> {
    let i = image_id as usize;
    if i >= ctx.images.len() || i >= ctx.cameras.len() {
        return None;
    }

    let mut cam = ctx.cameras[i].clone();
    if !viewpoint_correction {
        cam.translation = None;
    }
    let img = &ctx.images[i];
    let (iw, ih) = img.dimensions();
    let r_wc = crate::render::camera_rotation_matrix(&cam);

    let (sx, sy) = crate::render::project_world_dir_to_pixel(
        &r_wc,
        &cam,
        iw,
        ih,
        nalgebra::Vector3::from(wdir),
        ctx.plane_axis,
    )?;

    // Basic bounds check.
    if sx < 0.0 || sy < 0.0 || sx > (iw - 1) as f64 || sy > (ih - 1) as f64 {
        return None;
    }

    let (mut rgb, src_alpha) =
        img.sample_bilinear_linear_rgba(sx, sy, ctx.color_policy.input_decode);

    // Source alpha is coverage (blend::mod docs): a patch sampling a
    // transparent source pixel is not a patch sample at all; partial alpha
    // rides through as the patch source weight (the over-operator below
    // multiplies it into the patch weight exactly once).
    if !crate::sample::alpha_is_coverage(src_alpha) {
        return None;
    }

    // Apply vignetting correction.
    if let Some(vignette_res) = ctx.vignetting {
        if let Some(vig_params) = vignette_res.vignetting_for_image(i) {
            let r_norm =
                crate::photometric::vignetting::radius_norm_for_pixel(&cam, iw, ih, sx, sy);
            rgb = crate::photometric::vignetting::apply_vignetting_correction(
                rgb, vig_params, r_norm,
            );
        }
    }

    // Apply gain.
    if let Some(g) = ctx.gains.get(i) {
        if g.enabled {
            rgb[0] *= g.gain_rgb[0];
            rgb[1] *= g.gain_rgb[1];
            rgb[2] *= g.gain_rgb[2];
        }
    }

    Some((rgb, src_alpha))
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
fn sample_clone_patch(
    ctx: &PatchContext,
    patch_region: CropRect,
    image_id: Option<u32>,
    source_center_wdir: Option<nalgebra::Vector3<f64>>,
    target_center_out_xy: Option<(f64, f64)>,
    target_x_out: f64,
    target_y_out: f64,
    rot_inv: &nalgebra::Matrix3<f64>,
) -> Option<([f32; 3], f32)> {
    let image_id = image_id?;
    let source_center_wdir = source_center_wdir?;
    let (tcx_out, tcy_out) = target_center_out_xy?;
    if patch_region.is_empty() {
        return None;
    }

    let target_center_wdir = crate::render::world_direction_for_output_with_editor_f64(
        ctx.editor, rot_inv, tcx_out, tcy_out,
    );
    let target_wdir = crate::render::world_direction_for_output_with_editor_f64(
        ctx.editor,
        rot_inv,
        target_x_out,
        target_y_out,
    );

    let r_target = nalgebra::Rotation3::rotation_between(&target_center_wdir, &target_wdir)
        .unwrap_or_default();

    let source_wdir_vec = r_target * source_center_wdir;
    let source_wdir = [source_wdir_vec.x, source_wdir_vec.y, source_wdir_vec.z];

    // Clone patches should sample with viewpoint correction (if camera has translation).
    sample_image_patch(ctx, image_id, true, source_wdir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_editor(w: u32, h: u32) -> crate::panorama::EditorState {
        crate::panorama::EditorState {
            output_width: w,
            output_height: h,
            projection: crate::Projection::Spherical,
            ..Default::default()
        }
    }

    #[test]
    fn patch_validation_rejects_bad_mask_and_dst_lengths() {
        let patch = Patch {
            id: "bad-mask".to_string(),
            name: "bad".to_string(),
            enabled: true,
            region: CropRect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            mask: Some(crate::render::MaskImage {
                width: 1,
                height: 1,
                values: vec![255],
            }),
            source: PatchSource::Clone {
                source_yaw_deg: 0.0,
                source_pitch_deg: 0.0,
                clone_image_id: None,
            },
            opacity: 1.0,
            feather: 0.0,
            priority: 0,
        };
        let editor = mk_editor(1, 1);
        let images = Vec::new();
        let cameras = Vec::new();
        let gains = Vec::new();
        let ctx = PatchContext {
            images: &images,
            cameras: &cameras,
            localwarp: None,
            editor: &editor,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            vignetting: None,
            gains: &gains,
            plane_axis: "z",
            external_layers: None,
        };

        let mut short = vec![0.0f32; 3];
        let err = apply_patches_to_tile(&ctx, std::slice::from_ref(&patch), 0, 0, 1, 1, &mut short)
            .unwrap_err();
        assert!(format!("{err:#}").contains("destination buffer size mismatch"));

        let mut dst = vec![0.0f32; 4];
        let err = apply_patches_to_tile(&ctx, &[patch], 0, 0, 1, 1, &mut dst).unwrap_err();
        assert!(format!("{err:#}").contains("mask buffer size mismatch"));
    }

    #[test]
    fn external_layer_loads_float_dng_as_rgba_f32() {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("layer.dng");

        let w = 2u32;
        let h = 1u32;
        let rgb32f = vec![0.1f32, 0.2, 0.3, 0.9, 0.8, 0.7];
        crate::export::formats::tiff::write_dng_rgb32f(
            &path,
            w,
            h,
            &rgb32f,
            crate::export::options::TiffOptions::default(),
        )
        .unwrap();

        let layer =
            load_external_layer_image(&path, None, crate::color::OutputEncoding::Linear, 1, 1)
                .unwrap();
        assert_eq!(layer.width, w);
        assert_eq!(layer.height, h);
        assert!(matches!(layer.pixels, ExternalLayerPixels::RgbaF32(_)));

        let (rgb0, a0) = layer.sample_linear_rgba_nearest(0, 0).unwrap();
        assert!((rgb0[0] - 0.1).abs() < 1e-6);
        assert!((rgb0[1] - 0.2).abs() < 1e-6);
        assert!((rgb0[2] - 0.3).abs() < 1e-6);
        assert!((a0 - 1.0).abs() < 1e-6);

        let (rgb1, a1) = layer.sample_linear_rgba_nearest(1, 0).unwrap();
        assert!((rgb1[0] - 0.9).abs() < 1e-6);
        assert!((rgb1[1] - 0.8).abs() < 1e-6);
        assert!((rgb1[2] - 0.7).abs() < 1e-6);
        assert!((a1 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn external_layer_applies_with_source_alpha() {
        let patch_id = "p_ext".to_string();
        let patch = Patch {
            id: patch_id.clone(),
            name: "ext".to_string(),
            enabled: true,
            region: CropRect {
                x: 2,
                y: 3,
                width: 4,
                height: 4,
            },
            mask: None,
            source: PatchSource::ExternalLayer {
                rgb_path: PathBuf::from("assets/x.png"),
                alpha_path: None,
                encoding: "srgb".to_string(),
                scale_num: 1,
                scale_den: 1,
                rgb_content_hash: None,
                alpha_content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                resolved_rgb_path: None,
                resolved_alpha_path: None,
            },
            opacity: 1.0,
            feather: 0.0,
            priority: 0,
        };

        // 4x4 RGBA8: green with alpha=0 at (0,0), else 255.
        let w = 4u32;
        let h = 4u32;
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        for y in 0..h {
            for x in 0..w {
                let i = ((y as usize) * (w as usize) + (x as usize)) * 4;
                rgba[i] = 0;
                rgba[i + 1] = 255;
                rgba[i + 2] = 0;
                rgba[i + 3] = if x == 0 && y == 0 { 0 } else { 255 };
            }
        }
        let mut map = BTreeMap::new();
        map.insert(
            patch_id.clone(),
            ExternalLayerImage {
                width: w,
                height: h,
                scale_num: 1,
                scale_den: 1,
                encoding: crate::color::OutputEncoding::SRGB,
                pixels: ExternalLayerPixels::Rgba8(rgba),
            },
        );

        let cams: Vec<crate::types::CameraPose> = Vec::new();
        let imgs: Vec<crate::sample::SampleImage> = Vec::new();
        let gains: Vec<crate::photometric::exposure::ImageGain> = Vec::new();
        let editor = mk_editor(16, 16);

        let ctx = PatchContext {
            images: &imgs,
            cameras: &cams,
            localwarp: None,
            editor: &editor,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            vignetting: None,
            gains: &gains,
            plane_axis: "z",
            external_layers: Some(&map),
        };

        let tw = 16u32;
        let th = 16u32;
        let mut dst = vec![0.0f32; (tw as usize) * (th as usize) * 4];
        apply_patches_to_tile(&ctx, &[patch], 0, 0, tw, th, &mut dst).unwrap();

        let idx = |x: u32, y: u32| ((y as usize) * (tw as usize) + (x as usize)) * 4;

        // (2,3) maps to local (0,0) which has alpha=0 => unchanged.
        let i00 = idx(2, 3);
        assert_eq!(&dst[i00..i00 + 4], &[0.0, 0.0, 0.0, 0.0]);

        // (3,3) maps to local (1,0) alpha=1 => green applied.
        let i10 = idx(3, 3);
        assert!(dst[i10 + 1] > 0.95);
        assert!(dst[i10 + 3] > 0.95);
    }

    #[test]
    fn external_layer_is_patch_local_with_region_origin() {
        let patch_id = "p_origin".to_string();
        let patch = Patch {
            id: patch_id.clone(),
            name: "ext".to_string(),
            enabled: true,
            region: CropRect {
                x: 5,
                y: 7,
                width: 2,
                height: 2,
            },
            mask: None,
            source: PatchSource::ExternalLayer {
                rgb_path: PathBuf::from("x.png"),
                alpha_path: None,
                encoding: "linear".to_string(),
                scale_num: 1,
                scale_den: 1,
                rgb_content_hash: None,
                alpha_content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                resolved_rgb_path: None,
                resolved_alpha_path: None,
            },
            opacity: 1.0,
            feather: 0.0,
            priority: 0,
        };

        // 2x2 RGBA8 in *linear* encoding (so decode is v/255).
        // Pixel (0,0) = red, (1,0)=green, (0,1)=blue, (1,1)=white.
        let w = 2u32;
        let h = 2u32;
        let px = [
            [255u8, 0u8, 0u8, 255u8],
            [0u8, 255u8, 0u8, 255u8],
            [0u8, 0u8, 255u8, 255u8],
            [255u8, 255u8, 255u8, 255u8],
        ];
        let mut rgba = Vec::new();
        for p in px {
            rgba.extend_from_slice(&p);
        }
        let mut map = BTreeMap::new();
        map.insert(
            patch_id.clone(),
            ExternalLayerImage {
                width: w,
                height: h,
                scale_num: 1,
                scale_den: 1,
                encoding: crate::color::OutputEncoding::Linear,
                pixels: ExternalLayerPixels::Rgba8(rgba),
            },
        );

        let cams: Vec<crate::types::CameraPose> = Vec::new();
        let imgs: Vec<crate::sample::SampleImage> = Vec::new();
        let gains: Vec<crate::photometric::exposure::ImageGain> = Vec::new();
        let editor = mk_editor(32, 32);
        let ctx = PatchContext {
            images: &imgs,
            cameras: &cams,
            localwarp: None,
            editor: &editor,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            vignetting: None,
            gains: &gains,
            plane_axis: "z",
            external_layers: Some(&map),
        };

        let tw = 32u32;
        let th = 32u32;
        let mut dst = vec![0.0f32; (tw as usize) * (th as usize) * 4];
        apply_patches_to_tile(&ctx, &[patch], 0, 0, tw, th, &mut dst).unwrap();

        let idx = |x: u32, y: u32| ((y as usize) * (tw as usize) + (x as usize)) * 4;
        let i = idx(5, 7);
        assert!(dst[i] > 0.99 && dst[i + 1] < 1e-6 && dst[i + 2] < 1e-6);
    }

    #[test]
    fn external_layer_respects_scale_den() {
        let patch_id = "p_scale".to_string();
        let patch = Patch {
            id: patch_id.clone(),
            name: "ext".to_string(),
            enabled: true,
            region: CropRect {
                x: 0,
                y: 0,
                width: 4,
                height: 4,
            },
            mask: None,
            source: PatchSource::ExternalLayer {
                rgb_path: PathBuf::from("x.png"),
                alpha_path: None,
                encoding: "linear".to_string(),
                scale_num: 1,
                scale_den: 2,
                rgb_content_hash: None,
                alpha_content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                resolved_rgb_path: None,
                resolved_alpha_path: None,
            },
            opacity: 1.0,
            feather: 0.0,
            priority: 0,
        };

        // 2x2 pixels: top-left red, top-right green, bottom-left blue, bottom-right white.
        let w = 2u32;
        let h = 2u32;
        let px = [
            [255u8, 0u8, 0u8, 255u8],
            [0u8, 255u8, 0u8, 255u8],
            [0u8, 0u8, 255u8, 255u8],
            [255u8, 255u8, 255u8, 255u8],
        ];
        let mut rgba = Vec::new();
        for p in px {
            rgba.extend_from_slice(&p);
        }
        let mut map = BTreeMap::new();
        map.insert(
            patch_id.clone(),
            ExternalLayerImage {
                width: w,
                height: h,
                scale_num: 1,
                scale_den: 2,
                encoding: crate::color::OutputEncoding::Linear,
                pixels: ExternalLayerPixels::Rgba8(rgba),
            },
        );

        let cams: Vec<crate::types::CameraPose> = Vec::new();
        let imgs: Vec<crate::sample::SampleImage> = Vec::new();
        let gains: Vec<crate::photometric::exposure::ImageGain> = Vec::new();
        let editor = mk_editor(4, 4);
        let ctx = PatchContext {
            images: &imgs,
            cameras: &cams,
            localwarp: None,
            editor: &editor,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            vignetting: None,
            gains: &gains,
            plane_axis: "z",
            external_layers: Some(&map),
        };

        let tw = 4u32;
        let th = 4u32;
        let mut dst = vec![0.0f32; (tw as usize) * (th as usize) * 4];
        apply_patches_to_tile(&ctx, &[patch], 0, 0, tw, th, &mut dst).unwrap();

        let idx = |x: u32, y: u32| ((y as usize) * (tw as usize) + (x as usize)) * 4;
        // (0,0) and (1,0) should sample source (0,0) => red.
        for x in 0..2 {
            let i = idx(x, 0);
            assert!(dst[i] > 0.99 && dst[i + 1] < 1e-6 && dst[i + 2] < 1e-6);
        }
        // (3,3) should sample source (1,1) => white.
        let i = idx(3, 3);
        assert!(dst[i] > 0.99 && dst[i + 1] > 0.99 && dst[i + 2] > 0.99);
    }

    /// Patch compositing regressions (straight-alpha over operator).
    /// Layer: 2x1, pixel 0 = red opaque, pixel 1 = green at alpha 128.
    /// Encoding "linear" keeps the layer values exactly v/255.
    fn over_operator_patch() -> Patch {
        Patch {
            id: "over-test".to_string(),
            name: "over-test".to_string(),
            enabled: true,
            region: CropRect {
                x: 0,
                y: 0,
                width: 2,
                height: 1,
            },
            mask: None,
            source: PatchSource::ExternalLayer {
                rgb_path: std::path::PathBuf::from("over-test.png"),
                alpha_path: None,
                encoding: "linear".to_string(),
                scale_num: 1,
                scale_den: 1,
                rgb_content_hash: None,
                alpha_content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                resolved_rgb_path: None,
                resolved_alpha_path: None,
            },
            opacity: 1.0,
            feather: 0.0,
            priority: 0,
        }
    }

    fn over_operator_layer_map(patch: &Patch) -> BTreeMap<String, ExternalLayerImage> {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        let path = dir.path().join("over-test.png");
        let mut layer = image::RgbaImage::new(2, 1);
        layer.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        layer.put_pixel(1, 0, image::Rgba([0, 255, 0, 128]));
        image::save_buffer_with_format(
            &path,
            layer.as_raw(),
            2,
            1,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .unwrap();

        // The patch's resolved path must survive the map preload (the tempdir
        // file is read synchronously inside preload).
        let mut p = patch.clone();
        if let PatchSource::ExternalLayer {
            resolved_rgb_path, ..
        } = &mut p.source
        {
            *resolved_rgb_path = Some(path);
        }
        preload_external_layers_for_patches(std::slice::from_ref(&p)).unwrap()
    }

    /// A feathered/partly-opaque patch over UNCOVERED canvas must composite
    /// as straight alpha: the color is the patch's own color (never dimmed by
    /// the weight — the old operator produced `c = w*c_src`, a dark fringe),
    /// and the alpha carries the coverage.
    #[test]
    fn patch_over_transparent_canvas_is_straight_not_premultiplied() {
        let patch = over_operator_patch();
        let map = over_operator_layer_map(&patch);
        let imgs: Vec<crate::sample::SampleImage> = Vec::new();
        let cams: Vec<crate::types::CameraPose> = Vec::new();
        let gains: Vec<crate::photometric::exposure::ImageGain> = Vec::new();
        let editor = mk_editor(2, 1);
        let ctx = PatchContext {
            images: &imgs,
            cameras: &cams,
            localwarp: None,
            editor: &editor,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            vignetting: None,
            gains: &gains,
            plane_axis: "z",
            external_layers: Some(&map),
        };

        let mut dst = vec![0.0f32; 2 * 4]; // transparent canvas: rgb 0, a 0
        apply_patches_to_tile(&ctx, std::slice::from_ref(&patch), 0, 0, 2, 1, &mut dst).unwrap();

        // Pixel 0: opaque red — straight (1,0,0) with alpha 1.
        assert!((dst[0] - 1.0).abs() < 1e-6 && dst[1].abs() < 1e-6 && dst[2].abs() < 1e-6);
        assert!((dst[3] - 1.0).abs() < 1e-6);
        // Pixel 1: green at half alpha — STRAIGHT green (not w*green) with
        // alpha 128/255.
        assert!((dst[4] - 0.0).abs() < 1e-6);
        assert!((dst[5] - 1.0).abs() < 1e-6);
        assert!((dst[6] - 0.0).abs() < 1e-6);
        assert!((dst[7] - 128.0 / 255.0).abs() < 1e-6);
    }

    /// Over an OPAQUE destination the operator reduces exactly to the old
    /// linear mix (`c = c_dst*(1-w) + c_src*w`, alpha stays 1) — covered
    /// pixels are byte-identical to the previous behavior.
    #[test]
    fn patch_over_opaque_destination_matches_previous_mix() {
        let patch = over_operator_patch();
        let map = over_operator_layer_map(&patch);
        let imgs: Vec<crate::sample::SampleImage> = Vec::new();
        let cams: Vec<crate::types::CameraPose> = Vec::new();
        let gains: Vec<crate::photometric::exposure::ImageGain> = Vec::new();
        let editor = mk_editor(2, 1);
        let ctx = PatchContext {
            images: &imgs,
            cameras: &cams,
            localwarp: None,
            editor: &editor,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            vignetting: None,
            gains: &gains,
            plane_axis: "z",
            external_layers: Some(&map),
        };

        let gray = 0.5f32;
        let mut dst = vec![gray, gray, gray, 1.0, gray, gray, gray, 1.0];
        apply_patches_to_tile(&ctx, &[patch], 0, 0, 2, 1, &mut dst).unwrap();

        let w1 = 1.0f32;
        let r = gray * (1.0 - w1) + 1.0 * w1;
        assert!((dst[0] - r).abs() < 1e-6 && (dst[3] - 1.0).abs() < 1e-6);
        let w2 = 128.0f32 / 255.0;
        let g = gray * (1.0 - w2) + 1.0 * w2; // green channel of the mix
        assert!((dst[5] - g).abs() < 1e-6);
        // The premultiplied composite matches the old operator exactly:
        // c_out*a_out == c_src*w + c_dst*a_dst*(1-w).
        let pm_expect = 0.0 * w2 + gray * 1.0 * (1.0 - w2);
        assert!((dst[4] * dst[7] - pm_expect).abs() < 1e-6);
        assert!((dst[7] - 1.0).abs() < 1e-6);
    }
}
