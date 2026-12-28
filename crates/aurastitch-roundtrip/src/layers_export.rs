//! Individual-layers export writer (shared by the CLI `export-layers`
//! command and the desktop create flow).
//!
//! Renders one full-canvas warped layer per enabled source image (plus patch
//! and mask entries), encodes them (PNG8 or TIFF16), and writes the
//! `manifest.json` consumed by the roundtrip reimport bridge
//! ([`crate::layers_roundtrip`], [`crate::layers_bridge_photoshop`]).
//!
//! Extracted verbatim from the CLI handler so the desktop layers bundle is
//! byte-identical to `aurastitch-cli export-layers` for the same options.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context as _;

use crate::interop_pixel_hash;
use crate::layers_manifest;

/// Output encoding for layer files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayersExportFileFormat {
    /// 8-bit RGBA PNG per layer (`rgb` and `alpha` manifest fields point at
    /// the same file).
    Png,
    /// 16-bit TIFF per layer (respecting [`LayersExportOptions::tiff`]).
    Tiff16,
}

impl LayersExportFileFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            LayersExportFileFormat::Png => "png",
            LayersExportFileFormat::Tiff16 => "tiff16",
        }
    }
}

/// Layer pixel layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayersExportMode {
    /// Separate `_rgb.tif` + `_alpha.tif` files per layer.
    RgbAlpha,
    /// Single interleaved RGBA file per layer (`rgba.tif` / `.png`).
    Rgba,
}

impl LayersExportMode {
    pub fn as_str(self) -> &'static str {
        match self {
            LayersExportMode::RgbAlpha => "rgb+alpha",
            LayersExportMode::Rgba => "rgba",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LayersExportOptions {
    pub format: LayersExportFileFormat,
    pub mode: LayersExportMode,
    /// Integer downscale factor applied to the output canvas (1 = native).
    pub downscale: u32,
    /// Copy project masks into `<out_dir>/masks/` and list them in the
    /// manifest.
    pub include_masks: bool,
    /// Write `seam_labels.tif` when the artifacts carry a seam map.
    pub include_seam: bool,
    pub tiff: aurastitch_core::export::options::TiffOptions,
    /// Also write every layer into one Photoshop document,
    /// `<out_dir>/layers.psd` (or `.psb`): one layer per source image
    /// ("img <id>", project order, bottom first), then the patches and the
    /// blend planes, each cropped to its pixels; 8-bit for PNG layers,
    /// 16-bit for TIFF16. `None` = no document
    /// (byte-identical bundles).
    pub layered_psd: Option<aurastitch_core::export::formats::psd::PsdVersion>,
}

impl Default for LayersExportOptions {
    fn default() -> Self {
        Self {
            format: LayersExportFileFormat::Tiff16,
            mode: LayersExportMode::RgbAlpha,
            downscale: 1,
            include_masks: false,
            include_seam: false,
            tiff: aurastitch_core::export::options::TiffOptions::default(),
            layered_psd: None,
        }
    }
}

/// Name of the blended-panorama layer at the top of the layered document.
pub const BLENDED_LAYER_NAME: &str = "Blended panorama";

/// The layered Photoshop document being assembled, at the bundle's depth.
enum LayeredDoc {
    Eight(aurastitch_core::export::formats::psd::LayeredPsd<u8>),
    Sixteen(aurastitch_core::export::formats::psd::LayeredPsd<u16>),
}

impl LayeredDoc {
    fn new(format: LayersExportFileFormat, w: u32, h: u32) -> anyhow::Result<Self> {
        use aurastitch_core::export::formats::psd::LayeredPsd;
        Ok(match format {
            LayersExportFileFormat::Png => Self::Eight(LayeredPsd::new(w, h)?),
            LayersExportFileFormat::Tiff16 => Self::Sixteen(LayeredPsd::new(w, h)?),
        })
    }

    /// Add a linear straight-alpha layer, encoded exactly as the layer
    /// files are.
    fn add_linear(
        &mut self,
        name: &str,
        lin: &[f32],
        color_policy: &aurastitch_core::color::ColorPolicy,
    ) -> anyhow::Result<()> {
        match self {
            Self::Eight(doc) => doc.add_layer(name, &linear_to_rgba8(lin, color_policy)),
            Self::Sixteen(doc) => doc.add_layer(name, &linear_to_rgba16(lin, color_policy)),
        }
    }

    fn add_rgba8(&mut self, name: &str, rgba: &[u8]) -> anyhow::Result<()> {
        match self {
            Self::Eight(doc) => doc.add_layer(name, rgba),
            Self::Sixteen(doc) => {
                let promoted: Vec<u16> = rgba.iter().map(|&v| u16::from(v) * 257).collect();
                doc.add_layer(name, &promoted)
            }
        }
    }

    fn write(
        &self,
        path: &Path,
        icc: &[u8],
        version: aurastitch_core::export::formats::psd::PsdVersion,
    ) -> anyhow::Result<()> {
        match self {
            Self::Eight(doc) => doc.write(path, Some(icc), None, version),
            Self::Sixteen(doc) => doc.write(path, Some(icc), None, version),
        }
    }
}

fn linear_to_rgba8(lin: &[f32], color_policy: &aurastitch_core::color::ColorPolicy) -> Vec<u8> {
    let mut rgba8 = vec![0u8; lin.len()];
    for (dst, src) in rgba8
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(lin.as_chunks::<4>().0)
    {
        let c = color_policy.encode_linear_rgb_to_u8([src[0], src[1], src[2]]);
        dst[..3].copy_from_slice(&c);
        dst[3] = (src[3].clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    rgba8
}

fn linear_to_rgba16(lin: &[f32], color_policy: &aurastitch_core::color::ColorPolicy) -> Vec<u16> {
    let mut rgba16 = vec![0u16; lin.len()];
    for (dst, src) in rgba16
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(lin.as_chunks::<4>().0)
    {
        let c = color_policy.encode_linear_rgb_to_u16([src[0], src[1], src[2]]);
        dst[..3].copy_from_slice(&c);
        dst[3] = (src[3].clamp(0.0, 1.0) * 65535.0)
            .round()
            .clamp(0.0, 65535.0) as u16;
    }
    rgba16
}

/// Everything the writer needs, already computed. `project` must be the
/// (possibly bracket-remapped) project from the pipeline artifacts so patch
/// image references and gains line up with `rendered_images`.
pub struct LayersExportInputs<'a> {
    pub project: &'a aurastitch_project::AuraProjectV1,
    /// Fully loaded (and CA-corrected) source images, one per project image.
    pub rendered_images: &'a [image::DynamicImage],
    /// Solved cameras, one per project image (same order).
    pub cameras: &'a [aurastitch_core::types::CameraPose],
    pub masks: &'a BTreeMap<u32, aurastitch_core::render::MaskImage>,
    pub gains: &'a [aurastitch_core::photometric::exposure::ImageGain],
    pub vignetting: Option<&'a aurastitch_core::photometric::vignetting::VignettingResult>,
    pub localwarp: Option<&'a aurastitch_core::localwarp::LocalWarpSet>,
    pub seam: Option<&'a aurastitch_core::seam::SeamMap>,
    /// Pre-rendered blend planes to include as named layers. Empty = no plane
    /// layers (default-off byte identity). Rendered by
    /// `aurastitch_pipeline::blend_planes` and shared with the standalone
    /// `<stem>_exposure_<n>.tif` emission so both destinations carry identical
    /// pixels.
    pub blend_planes: &'a [BlendPlaneLayerInput],
    /// The blended panorama at the layers canvas, added as the top layer
    /// ("Blended panorama") of the layered Photoshop document only. Ignored
    /// without [`LayersExportOptions::layered_psd`]; `None` = layers only.
    pub blended: Option<&'a image::RgbaImage>,
    /// Directory of `project` — resolves project-relative image/mask paths.
    pub project_dir: &'a Path,
    /// Destination directory (created if missing).
    pub out_dir: &'a Path,
}

/// One pre-rendered blend plane handed to [`write_layers_export`].
#[derive(Debug, Clone)]
pub struct BlendPlaneLayerInput {
    /// Zero-based plane index in exposure-level order (darkest first); must
    /// match the standalone `<stem>_exposure_<n>.tif` numbering.
    pub plane_index: u32,
    /// False = LDR plane ("Exposure N"). HDR planes are not emitted yet.
    pub hdr: bool,
    /// Project image ids of the exposure group (manifest provenance).
    pub source_image_ids: Vec<u32>,
    /// Full-canvas plane content (RGBA 8-bit, coverage alpha).
    pub rgba: image::RgbaImage,
}

fn fallback_camera() -> aurastitch_core::types::CameraPose {
    aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 1.0,
        lens: None,
        ca: None,
        translation: None,
    }
}

fn stable_image_id(
    project_dir: &Path,
    image_path: &Path,
    content_hash: Option<&str>,
) -> anyhow::Result<String> {
    let img_abs = if image_path.is_absolute() {
        image_path.to_path_buf()
    } else {
        project_dir.join(image_path)
    };
    let hash = match content_hash {
        Some(h) if !h.is_empty() => h.to_string(),
        _ => aurastitch_project::compute_image_hash_first_1mb(&img_abs)
            .with_context(|| format!("compute sha256-first-1mb for {}", img_abs.display()))?,
    };
    Ok(format!("sha256-first-1mb:{hash}"))
}

/// Artifact paths written for a layer export (color, alpha, seam, preview).
type LayerArtifactPaths = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
fn encode_layer_files(
    rgb_path: &Path,
    alpha_path: &Path,
    out_w: u32,
    out_h: u32,
    lin: &[f32],
    format: LayersExportFileFormat,
    mode: LayersExportMode,
    color_policy: &aurastitch_core::color::ColorPolicy,
    tiff_opts: aurastitch_core::export::options::TiffOptions,
) -> anyhow::Result<LayerArtifactPaths> {
    let n = (out_w as usize) * (out_h as usize);
    match format {
        LayersExportFileFormat::Png => {
            let mut rgba8 = vec![0u8; n * 4];
            for p in 0..n {
                let si = p * 4;
                let di = p * 4;
                let rgb = [lin[si], lin[si + 1], lin[si + 2]];
                let c = color_policy.encode_linear_rgb_to_u8(rgb);
                rgba8[di] = c[0];
                rgba8[di + 1] = c[1];
                rgba8[di + 2] = c[2];
                rgba8[di + 3] = (lin[si + 3].clamp(0.0, 1.0) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
            let h = interop_pixel_hash::hash_rgba8_v1(out_w, out_h, &rgba8);
            aurastitch_core::export::formats::png::write_rgba8_png(rgb_path, out_w, out_h, &rgba8)?;
            Ok((
                Some(h.clone()),
                Some(h),
                Some("rgba8".to_string()),
                Some("rgba8".to_string()),
            ))
        }
        LayersExportFileFormat::Tiff16 => match mode {
            LayersExportMode::Rgba => {
                let mut rgba16 = vec![0u16; n * 4];
                for p in 0..n {
                    let si = p * 4;
                    let di = p * 4;
                    let rgb = [lin[si], lin[si + 1], lin[si + 2]];
                    let c = color_policy.encode_linear_rgb_to_u16(rgb);
                    rgba16[di] = c[0];
                    rgba16[di + 1] = c[1];
                    rgba16[di + 2] = c[2];
                    rgba16[di + 3] = (lin[si + 3].clamp(0.0, 1.0) * 65535.0)
                        .round()
                        .clamp(0.0, 65535.0) as u16;
                }
                let h = interop_pixel_hash::hash_rgba16_v1(out_w, out_h, &rgba16);
                aurastitch_core::export::formats::tiff::write_rgba16_tiff(
                    rgb_path, out_w, out_h, &rgba16, tiff_opts,
                )?;
                Ok((
                    Some(h.clone()),
                    Some(h),
                    Some("rgba16".to_string()),
                    Some("rgba16".to_string()),
                ))
            }
            LayersExportMode::RgbAlpha => {
                let mut rgb16 = vec![0u16; n * 3];
                let mut a16 = vec![0u16; n];
                for p in 0..n {
                    let si = p * 4;
                    let rgb = [lin[si], lin[si + 1], lin[si + 2]];
                    let c = color_policy.encode_linear_rgb_to_u16(rgb);
                    rgb16[p * 3] = c[0];
                    rgb16[p * 3 + 1] = c[1];
                    rgb16[p * 3 + 2] = c[2];
                    a16[p] = (lin[si + 3].clamp(0.0, 1.0) * 65535.0)
                        .round()
                        .clamp(0.0, 65535.0) as u16;
                }
                let rh = interop_pixel_hash::hash_rgb16_v1(out_w, out_h, &rgb16);
                let ah = interop_pixel_hash::hash_gray16_v1(out_w, out_h, &a16);
                aurastitch_core::export::formats::tiff::write_rgb16_tiff(
                    rgb_path, out_w, out_h, &rgb16, tiff_opts,
                )?;
                aurastitch_core::export::formats::tiff::write_gray16_tiff(
                    alpha_path, out_w, out_h, &a16, tiff_opts,
                )?;
                Ok((
                    Some(rh),
                    Some(ah),
                    Some("rgb16".to_string()),
                    Some("gray16".to_string()),
                ))
            }
        },
    }
}

fn layer_file_names(
    base: &str,
    format: LayersExportFileFormat,
    mode: LayersExportMode,
) -> (String, String) {
    match format {
        LayersExportFileFormat::Png => {
            let name = format!("{base}.png");
            (name.clone(), name)
        }
        LayersExportFileFormat::Tiff16 => match mode {
            LayersExportMode::Rgba => {
                let name = format!("{base}.tif");
                (name.clone(), name)
            }
            LayersExportMode::RgbAlpha => (format!("{base}_rgb.tif"), format!("{base}_alpha.tif")),
        },
    }
}

fn write_seam_labels_tiff(out: &Path, seam: &aurastitch_core::seam::SeamMap) -> anyhow::Result<()> {
    let aurastitch_core::seam::SeamMap::LabelMap {
        width,
        height,
        labels,
    } = seam;
    if *width == 0 || *height == 0 {
        anyhow::bail!("seam map is empty");
    }
    let expected = (*width as usize) * (*height as usize);
    if labels.len() != expected {
        anyhow::bail!("seam label length mismatch");
    }
    aurastitch_core::export::formats::tiff::write_gray16_tiff(
        out,
        *width,
        *height,
        labels,
        aurastitch_core::export::options::TiffOptions::default(),
    )?;
    Ok(())
}

/// Render + write the individual-layers bundle. Returns the manifest that was
/// written to `<out_dir>/manifest.json`.
pub fn write_layers_export(
    inputs: &LayersExportInputs<'_>,
    options: &LayersExportOptions,
) -> anyhow::Result<layers_manifest::LayersManifestV1> {
    let project = inputs.project;
    let out_dir = inputs.out_dir;
    std::fs::create_dir_all(out_dir)?;

    let ds = options.downscale.max(1);
    let mut editor = project.editor.clone();
    editor.output_width = (editor.output_width / ds).max(1);
    editor.output_height = (editor.output_height / ds).max(1);
    if let Some(c) = editor.crop_rect.as_mut() {
        c.x /= ds;
        c.y /= ds;
        c.width = (c.width / ds).max(1);
        c.height = (c.height / ds).max(1);
    }
    let (out_w, out_h) = editor.output_size();

    let format_str = options.format.as_str();
    let color_policy = aurastitch_core::color::ColorPolicy::with_strings(
        "linear-srgb",
        {
            let ldr_req = project.output.requested_ldr_profile();
            aurastitch_core::color::resolve_output_profile(
                &ldr_req,
                format_str,
                aurastitch_core::color::OutputPixelKind::Ldr,
            )
            .resolved
        }
        .as_str(),
        project.output.input_assume.as_str(),
    );
    let input_decode = color_policy.input_decode;
    let plane_axis = project
        .optimize
        .as_ref()
        .map(|o| o.viewpoint_plane_axis.as_str())
        .unwrap_or("z");

    let mut psd_doc = match options.layered_psd {
        Some(_) => Some(LayeredDoc::new(options.format, out_w, out_h)?),
        None => None,
    };

    let mut layers: Vec<layers_manifest::LayerEntryV1> = Vec::new();
    for (idx, img) in project.images.iter().enumerate() {
        let stable_id = stable_image_id(
            inputs.project_dir,
            &img.image.path,
            img.image.content_hash.as_deref(),
        )?;

        let lin = aurastitch_core::export::layers::render_warped_layer_linear_rgba(
            inputs.rendered_images,
            inputs.cameras,
            &editor,
            inputs.masks,
            inputs.gains,
            input_decode,
            inputs.localwarp,
            plane_axis,
            idx,
            out_w,
            out_h,
        )?;

        let base = format!("layer_{idx:03}");
        let (rgb_name, alpha_name) = layer_file_names(&base, options.format, options.mode);
        let rgb_path = out_dir.join(&rgb_name);
        let alpha_path = out_dir.join(&alpha_name);

        let pixel_hash_alg: Option<String> =
            Some(interop_pixel_hash::PIXEL_HASH_ALG_V1.to_string());
        let (rgb_pixel_hash, alpha_pixel_hash, rgb_pixel_format, alpha_pixel_format) =
            encode_layer_files(
                &rgb_path,
                &alpha_path,
                out_w,
                out_h,
                &lin,
                options.format,
                options.mode,
                &color_policy,
                options.tiff,
            )?;
        if let Some(doc) = psd_doc.as_mut() {
            doc.add_linear(&format!("img {}", img.id), &lin, &color_policy)?;
        }

        let gain_rgb = inputs
            .gains
            .get(idx)
            .map(|g| g.gain_rgb)
            .unwrap_or([1.0, 1.0, 1.0]);

        layers.push(layers_manifest::LayerEntryV1 {
            image_id: img.id,
            image_stable_id: Some(stable_id),
            source_path: img.image.path.display().to_string(),
            lens_group_id: img.lens_group_id.clone(),
            gain_rgb,
            rgb: rgb_name,
            alpha: alpha_name,
            rgb_pixel_hash,
            alpha_pixel_hash,
            pixel_hash_alg,
            rgb_pixel_format,
            alpha_pixel_format,
            rgb_width: Some(out_w),
            rgb_height: Some(out_h),
            camera: layers_manifest::CameraPoseManifestV1 {
                rotation: inputs
                    .cameras
                    .get(idx)
                    .unwrap_or(&fallback_camera())
                    .rotation,
                focal_length_px: inputs
                    .cameras
                    .get(idx)
                    .unwrap_or(&fallback_camera())
                    .focal_length_px,
                translation: inputs
                    .cameras
                    .get(idx)
                    .unwrap_or(&fallback_camera())
                    .translation,
            },
        });
    }

    let mut patch_entries: Vec<layers_manifest::PatchEntryV1> = Vec::new();
    for (idx, patch) in project.patches.iter().enumerate() {
        let lin = aurastitch_core::export::layers::render_patch_layer_linear_rgba(
            inputs.rendered_images,
            inputs.cameras,
            &editor,
            color_policy,
            inputs.vignetting,
            inputs.gains,
            inputs.localwarp,
            patch,
            plane_axis,
            out_w,
            out_h,
        )?;

        let base = format!("patch_{idx:03}");
        let (rgb_name, alpha_name) = layer_file_names(&base, options.format, options.mode);
        let rgb_path = out_dir.join(&rgb_name);
        let alpha_path = out_dir.join(&alpha_name);

        let pixel_hash_alg: Option<String> =
            Some(interop_pixel_hash::PIXEL_HASH_ALG_V1.to_string());
        let (rgb_pixel_hash, alpha_pixel_hash, rgb_pixel_format, alpha_pixel_format) =
            encode_layer_files(
                &rgb_path,
                &alpha_path,
                out_w,
                out_h,
                &lin,
                options.format,
                options.mode,
                &color_policy,
                options.tiff,
            )?;
        if let Some(doc) = psd_doc.as_mut() {
            let name = if patch.name.trim().is_empty() {
                format!("patch {}", patch.id)
            } else {
                patch.name.clone()
            };
            doc.add_linear(&name, &lin, &color_policy)?;
        }

        patch_entries.push(layers_manifest::PatchEntryV1 {
            patch_id: patch.id.clone(),
            name: patch.name.clone(),
            rgb: rgb_name,
            alpha: alpha_name,
            rgb_pixel_hash,
            alpha_pixel_hash,
            pixel_hash_alg,
            rgb_pixel_format,
            alpha_pixel_format,
            rgb_width: Some(out_w),
            rgb_height: Some(out_h),
        });
    }

    // Blend-plane layers. Written with the same RGBA 8-bit LZW TIFF writer as
    // the standalone `<stem>_exposure_<n>.tif` plane files, so a plane is
    // byte-identical in both destinations for the same rendered content.
    let mut blend_plane_entries: Vec<layers_manifest::BlendPlaneEntryV1> = Vec::new();
    for plane in inputs.blend_planes {
        if plane.rgba.dimensions() != (out_w, out_h) {
            anyhow::bail!(
                "blend plane {} is {}x{} but the layers canvas is {}x{}; \
                 blend-plane layers require the plane rendered at the (downscaled) \
                 export canvas — pass downscale 1 with blend planes",
                plane.plane_index,
                plane.rgba.dimensions().0,
                plane.rgba.dimensions().1,
                out_w,
                out_h
            );
        }
        let base = format!("blend_plane_{:03}", plane.plane_index);
        let file_name = format!("{base}.tif");
        let path = out_dir.join(&file_name);
        aurastitch_core::blend_planes::write_blend_plane_tiff(&path, &plane.rgba)?;
        let hash = interop_pixel_hash::hash_rgba8_v1(out_w, out_h, plane.rgba.as_raw());
        let name = layers_manifest::blend_plane_layer_name(plane.plane_index, plane.hdr);
        if let Some(doc) = psd_doc.as_mut() {
            doc.add_rgba8(&name, plane.rgba.as_raw())?;
        }
        blend_plane_entries.push(layers_manifest::BlendPlaneEntryV1 {
            name,
            plane_index: plane.plane_index,
            hdr: plane.hdr,
            source_image_ids: plane.source_image_ids.clone(),
            rgb: file_name.clone(),
            alpha: file_name,
            rgb_pixel_hash: Some(hash.clone()),
            alpha_pixel_hash: Some(hash),
            pixel_hash_alg: Some(interop_pixel_hash::PIXEL_HASH_ALG_V1.to_string()),
            rgb_pixel_format: Some("rgba8".to_string()),
            alpha_pixel_format: Some("rgba8".to_string()),
            rgb_width: Some(out_w),
            rgb_height: Some(out_h),
        });
    }

    if let (Some(doc), Some(blended)) = (psd_doc.as_mut(), inputs.blended) {
        if blended.dimensions() != (out_w, out_h) {
            anyhow::bail!(
                "blended panorama is {}x{} but the layers canvas is {}x{}; \
                 the blended layer needs the panorama rendered at the export canvas",
                blended.width(),
                blended.height(),
                out_w,
                out_h
            );
        }
        doc.add_rgba8(BLENDED_LAYER_NAME, blended.as_raw())?;
    }

    let localwarp_enabled = inputs.localwarp.is_some_and(|lw| !lw.is_empty());

    let layered_psd = match (psd_doc.as_ref(), options.layered_psd) {
        (Some(doc), Some(version)) => {
            use aurastitch_core::export::formats::psd::PsdVersion;
            let name = match version {
                PsdVersion::Psd => "layers.psd",
                PsdVersion::Psb => "layers.psb",
            };
            let icc = aurastitch_core::color::build_output_icc_profile_bytes(
                color_policy.output_primaries,
                color_policy.output,
            );
            doc.write(&out_dir.join(name), &icc, version)
                .with_context(|| format!("write {name}"))?;
            Some(name.to_string())
        }
        _ => None,
    };

    let mut mask_entries: Vec<layers_manifest::MaskEntryV1> = Vec::new();
    if options.include_masks {
        let masks_dir = out_dir.join("masks");
        std::fs::create_dir_all(&masks_dir)?;
        for (image_id, m) in &project.masks {
            let img = project.images.get(*image_id as usize).with_context(|| {
                format!(
                    "mask references missing image_id={} (project has {} images)",
                    image_id,
                    project.images.len()
                )
            })?;
            let stable_id = stable_image_id(
                inputs.project_dir,
                &img.image.path,
                img.image.content_hash.as_deref(),
            )?;

            let src = inputs.project_dir.join(&m.path);
            let dst_name = if let Some(name) = src.file_name().and_then(|s| s.to_str()) {
                format!("mask_{image_id}_{name}")
            } else {
                format!("mask_{image_id}.png")
            };
            let dst = masks_dir.join(&dst_name);

            aurastitch_core::input_guard::read_regular_file(&src)
                .and_then(|bytes| std::fs::write(&dst, bytes))
                .with_context(|| format!("copy mask {} -> {}", src.display(), dst.display()))?;

            // Mask hash for roundtrip integrity (required if we export masks).
            let mh = (|| -> anyhow::Result<String> {
                let img = aurastitch_core::input::load_image(&dst)
                    .with_context(|| format!("decode {}", dst.display()))?;
                let mask = aurastitch_core::render::MaskImage::from_image_rgb(&img);
                Ok(aurastitch_project::compute_mask_hash(&mask))
            })()
            .with_context(|| format!("compute mask hash for {}", dst.display()))?;

            mask_entries.push(layers_manifest::MaskEntryV1 {
                image_id: *image_id,
                image_stable_id: Some(stable_id),
                path: format!("masks/{dst_name}"),
                mask_hash: Some(mh),
                mask_hash_alg: Some("mask-values-sha256-v1".to_string()),
            });
        }
    }

    let manifest = layers_manifest::LayersManifestV1 {
        version: 1,
        output_width: out_w,
        output_height: out_h,
        downscale: ds,
        format: format_str.to_string(),
        layers_mode: options.mode.as_str().to_string(),
        seam: Some(project.photometric.seam.clone()),
        seam_mode: Some(project.photometric.seam_mode.clone()),
        blend: Some(project.photometric.blend.clone()),
        multiband_levels: project.photometric.multiband_levels,
        feather_radius: project.photometric.feather_radius,
        seam_mincut_band: project.photometric.seam_mincut_band,
        seam_precision: project.photometric.seam_precision,
        seam_init: project.photometric.seam_init,
        exposure_fusion: project.photometric.exposure_fusion,
        zero_overlap: Some(project.photometric.zero_overlap),
        mask_behavior: Some(project.photometric.mask_behavior.clone()),
        color_working: "linear-srgb".to_string(),
        color_output: project.output.colorspace.clone(),
        input_assume: project.output.input_assume.clone(),
        viewpoint_plane_axis: plane_axis.to_string(),
        localwarp_enabled,
        editor: layers_manifest::EditorManifestV1 {
            projection: project.editor.projection.as_str().to_string(),
            global_yaw_deg: editor.global_yaw_deg,
            global_pitch_deg: editor.global_pitch_deg,
            global_roll_deg: editor.global_roll_deg,
            base_output_width: Some(editor.output_width),
            base_output_height: Some(editor.output_height),
            crop_rect: editor
                .crop_rect
                .as_ref()
                .map(|c| layers_manifest::CropRectManifestV1 {
                    x: c.x,
                    y: c.y,
                    width: c.width,
                    height: c.height,
                }),
        },
        layers,
        patches: patch_entries,
        blend_planes: blend_plane_entries,
        masks: mask_entries,
        layered_psd,
    };
    std::fs::write(
        out_dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;

    if options.include_seam {
        if let Some(seam) = inputs.seam {
            write_seam_labels_tiff(&out_dir.join("seam_labels.tif"), seam)?;
        }
    }

    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurastitch_core::types::CameraPose;
    use aurastitch_project::{
        AuraProjectV1, ImageRef, MaskRefV1, OutputSettingsV1, ProjectImageV1,
    };
    use image::GenericImageView as _;

    fn rotation_yaw_y(deg: f64) -> [[f64; 3]; 3] {
        let r = deg.to_radians();
        let (s, c) = r.sin_cos();
        [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]
    }

    fn test_image(path: &Path) {
        let mut img = image::RgbaImage::new(64, 32);
        for y in 0..32u32 {
            for x in 0..64u32 {
                let v = ((x.wrapping_mul(3) + y.wrapping_mul(7)) & 0xFF) as u8;
                img.put_pixel(x, y, image::Rgba([v, 255 - v, v ^ 0x55, 255]));
            }
        }
        img.save(path).unwrap();
    }

    fn test_image_ref(name: &str, id: u32) -> ProjectImageV1 {
        ProjectImageV1 {
            id,
            image: ImageRef {
                path: std::path::PathBuf::from(name),
                content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            exif: None,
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

    fn test_project(dir: &Path) -> AuraProjectV1 {
        test_image(&dir.join("a.png"));
        test_image(&dir.join("b.png"));
        AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![test_image_ref("a.png", 0), test_image_ref("b.png", 1)],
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
            photometric: aurastitch_project::PhotometricSettingsV1::default(),
            output: OutputSettingsV1 {
                colorspace: "srgb".to_string(),
                input_assume: "srgb".to_string(),
                ..OutputSettingsV1 {
                    format: "png".to_string(),
                    ldr_profile: None,
                    hdr_profile: None,
                    stereo_layout: "separate".to_string(),
                    dither: Default::default(),
                    colorspace: String::new(),
                    input_assume: String::new(),

                    blend_planes: false,
                    hdr_blend_planes: false,
                }
            },
            color_management: aurastitch_project::ColorManagementSettingsV1::default(),
            metadata: aurastitch_project::ProjectMetadataV1::default(),
            metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState {
                output_width: 64,
                output_height: 32,
                projection: aurastitch_core::Projection::Spherical,
                ..Default::default()
            },
            parallax: Default::default(),
            editor_ui: aurastitch_project::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        }
    }

    fn test_cameras() -> Vec<CameraPose> {
        vec![
            CameraPose {
                rotation: rotation_yaw_y(-20.0),
                focal_length_px: 40.0,
                lens: None,
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: rotation_yaw_y(20.0),
                focal_length_px: 40.0,
                lens: None,
                ca: None,
                translation: None,
            },
        ]
    }

    fn loaded_images(dir: &Path, n: usize) -> Vec<image::DynamicImage> {
        (0..n)
            .map(|i| {
                aurastitch_core::input::load_image(&dir.join(format!(
                    "{}.png",
                    char::from_u32('a' as u32 + i as u32).unwrap()
                )))
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn tiff16_rgb_alpha_writes_layers_and_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let project = test_project(dir.path());
        let images = loaded_images(dir.path(), 2);
        let cameras = test_cameras();
        let masks = BTreeMap::new();
        let gains: Vec<aurastitch_core::photometric::exposure::ImageGain> = Vec::new();
        let no_planes: Vec<BlendPlaneLayerInput> = Vec::new();
        let inputs = LayersExportInputs {
            project: &project,
            rendered_images: &images,
            cameras: &cameras,
            masks: &masks,
            gains: &gains,
            vignetting: None,
            localwarp: None,
            seam: None,
            blend_planes: &no_planes,
            blended: None,
            project_dir: dir.path(),
            out_dir: out.path(),
        };
        let options = LayersExportOptions::default();

        let manifest = write_layers_export(&inputs, &options).unwrap();

        assert_eq!(manifest.layers.len(), 2);
        assert_eq!(manifest.output_width, 64);
        assert_eq!(manifest.output_height, 32);
        assert_eq!(manifest.format, "tiff16");
        assert_eq!(manifest.layers_mode, "rgb+alpha");
        for (idx, layer) in manifest.layers.iter().enumerate() {
            assert_eq!(layer.image_id, idx as u32);
            assert!(layer
                .image_stable_id
                .as_deref()
                .unwrap_or("")
                .starts_with("sha256-first-1mb:"));
            assert_eq!(layer.rgb_pixel_format.as_deref(), Some("rgb16"));
            assert_eq!(layer.alpha_pixel_format.as_deref(), Some("gray16"));
            assert!(layer.rgb_pixel_hash.is_some());
            assert!(layer.alpha_pixel_hash.is_some());
            let rgb_path = out.path().join(&layer.rgb);
            let alpha_path = out.path().join(&layer.alpha);
            assert!(rgb_path.is_file(), "missing {}", rgb_path.display());
            assert!(alpha_path.is_file(), "missing {}", alpha_path.display());
            assert_eq!(layer.rgb_width, Some(64));
            assert_eq!(layer.rgb_height, Some(32));
            assert_eq!(layer.gain_rgb, [1.0, 1.0, 1.0]);
            let img = image::open(&rgb_path).unwrap();
            assert_eq!(img.dimensions(), (64, 32));
        }

        // The manifest on disk must round-trip to the same content.
        let raw = std::fs::read(out.path().join("manifest.json")).unwrap();
        let parsed: layers_manifest::LayersManifestV1 = serde_json::from_slice(&raw).unwrap();
        assert_eq!(parsed.layers.len(), 2);
        assert_eq!(parsed.layers[0].rgb, manifest.layers[0].rgb);
        // Skip-at-default: no planes requested -> no plane section at all.
        assert!(
            !String::from_utf8_lossy(&raw).contains("blend_planes"),
            "default (plane-less) manifest must not carry a blend_planes key"
        );
    }

    /// The layers of an 8-bit RLE PSD: (name, top/left/bottom/right, channel
    /// rows by id order -1, 0, 1, 2).
    #[allow(clippy::type_complexity)]
    fn psd8_layers(bytes: &[u8]) -> Vec<(String, [i32; 4], Vec<Vec<u8>>)> {
        let be16 = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]) as usize;
        let be32 = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!(&bytes[..6], b"8BPS\0\x01");
        assert_eq!(be16(22), 8);
        let mut at = 26;
        at += 4 + be32(at);
        at += 4 + be32(at);
        at += 8; // section and layer info lengths
        let count = -(be16(at) as i16) as usize;
        at += 2;
        let mut records = Vec::new();
        for _ in 0..count {
            let b: Vec<i32> = (0..4).map(|i| be32(at + 4 * i) as i32).collect();
            at += 16;
            let n = be16(at);
            at += 2 + n * 6 + 12;
            let extra = be32(at);
            let name_at = at + 12;
            let name = String::from_utf8(
                bytes[name_at + 1..name_at + 1 + bytes[name_at] as usize].to_vec(),
            )
            .unwrap();
            at += 4 + extra;
            records.push((name, [b[0], b[1], b[2], b[3]], n));
        }
        let mut layers = Vec::new();
        for (name, b, n) in records {
            let (h, w) = ((b[2] - b[0]) as usize, (b[3] - b[1]) as usize);
            let mut channels = Vec::new();
            for _ in 0..n {
                let tag = be16(at);
                at += 2;
                let mut raw = Vec::new();
                if tag == 1 {
                    let counts: Vec<usize> = (0..h).map(|i| be16(at + 2 * i)).collect();
                    at += 2 * h;
                    for count in counts {
                        let (mut i, end) = (at, at + count);
                        while i < end {
                            let c = bytes[i] as i8;
                            i += 1;
                            if c >= 0 {
                                raw.extend_from_slice(&bytes[i..i + c as usize + 1]);
                                i += c as usize + 1;
                            } else if c != -128 {
                                raw.extend(std::iter::repeat_n(
                                    bytes[i],
                                    (1 - i32::from(c)) as usize,
                                ));
                                i += 1;
                            }
                        }
                        at = end;
                    }
                    assert_eq!(raw.len(), w * h);
                }
                channels.push(raw);
            }
            layers.push((name, b, channels));
        }
        layers
    }

    #[test]
    fn layered_psd_holds_every_layer_file_cropped() {
        let dir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let project = test_project(dir.path());
        let images = loaded_images(dir.path(), 2);
        let cameras = test_cameras();
        let masks = BTreeMap::new();
        let gains: Vec<aurastitch_core::photometric::exposure::ImageGain> = Vec::new();
        let no_planes: Vec<BlendPlaneLayerInput> = Vec::new();
        let inputs = LayersExportInputs {
            project: &project,
            rendered_images: &images,
            cameras: &cameras,
            masks: &masks,
            gains: &gains,
            vignetting: None,
            localwarp: None,
            seam: None,
            blend_planes: &no_planes,
            blended: None,
            project_dir: dir.path(),
            out_dir: out.path(),
        };
        let options = LayersExportOptions {
            format: LayersExportFileFormat::Png,
            mode: LayersExportMode::Rgba,
            layered_psd: Some(aurastitch_core::export::formats::psd::PsdVersion::Psd),
            ..Default::default()
        };

        let manifest = write_layers_export(&inputs, &options).unwrap();
        assert_eq!(manifest.layered_psd.as_deref(), Some("layers.psd"));
        let raw = std::fs::read(out.path().join("manifest.json")).unwrap();
        assert!(String::from_utf8_lossy(&raw).contains("\"layered_psd\": \"layers.psd\""));

        let layers = psd8_layers(&std::fs::read(out.path().join("layers.psd")).unwrap());
        assert_eq!(layers.len(), manifest.layers.len());
        for (entry, (name, b, channels)) in manifest.layers.iter().zip(&layers) {
            assert_eq!(name, &format!("img {}", entry.image_id));
            let file = image::open(out.path().join(&entry.rgb)).unwrap().to_rgba8();
            assert!(b[2] > b[0] && b[3] > b[1], "{name} has pixels");
            for (k, c) in [3usize, 0, 1, 2].into_iter().enumerate() {
                let mut crop = Vec::new();
                for y in b[0]..b[2] {
                    for x in b[1]..b[3] {
                        crop.push(file.get_pixel(x as u32, y as u32)[c]);
                    }
                }
                assert_eq!(channels[k], crop, "{name} channel {c}");
            }
            // Nothing visible outside the layer rectangle.
            for (x, y, px) in file.enumerate_pixels() {
                let inside =
                    (b[1]..b[3]).contains(&(x as i32)) && (b[0]..b[2]).contains(&(y as i32));
                assert!(
                    inside || px[3] == 0,
                    "{name} pixel {x},{y} outside its bounds"
                );
            }
        }
    }

    #[test]
    fn blended_panorama_is_the_top_layer_of_the_document() {
        let dir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let project = test_project(dir.path());
        let images = loaded_images(dir.path(), 2);
        let cameras = test_cameras();
        let masks = BTreeMap::new();
        let gains: Vec<aurastitch_core::photometric::exposure::ImageGain> = Vec::new();
        let no_planes: Vec<BlendPlaneLayerInput> = Vec::new();
        let (w, h) = project.editor.output_size();
        let blended = image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([(x % 251) as u8, (y % 241) as u8, 77, 255])
        });
        let mut inputs = LayersExportInputs {
            project: &project,
            rendered_images: &images,
            cameras: &cameras,
            masks: &masks,
            gains: &gains,
            vignetting: None,
            localwarp: None,
            seam: None,
            blend_planes: &no_planes,
            blended: Some(&blended),
            project_dir: dir.path(),
            out_dir: out.path(),
        };
        let options = LayersExportOptions {
            format: LayersExportFileFormat::Png,
            mode: LayersExportMode::Rgba,
            layered_psd: Some(aurastitch_core::export::formats::psd::PsdVersion::Psd),
            ..Default::default()
        };
        let manifest = write_layers_export(&inputs, &options).unwrap();
        let layers = psd8_layers(&std::fs::read(out.path().join("layers.psd")).unwrap());
        assert_eq!(layers.len(), manifest.layers.len() + 1);
        let (name, b, channels) = layers.last().unwrap();
        assert_eq!(name, BLENDED_LAYER_NAME);
        assert_eq!(*b, [0, 0, h as i32, w as i32]);
        for (k, c) in [3usize, 0, 1, 2].into_iter().enumerate() {
            let plane: Vec<u8> = blended.pixels().map(|p| p[c]).collect();
            assert_eq!(channels[k], plane, "channel {c}");
        }
        // The layer files and the manifest are unchanged by the blended layer.
        assert!(manifest.layers.iter().all(|l| l.rgb.starts_with("layer_")));

        let small = image::RgbaImage::new(w / 2, h);
        inputs.blended = Some(&small);
        let err = write_layers_export(&inputs, &options).unwrap_err();
        assert!(err.to_string().contains("layers canvas"), "{err}");
    }

    #[test]
    fn png_rgba_mode_uses_single_file_per_layer() {
        let dir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let project = test_project(dir.path());
        let images = loaded_images(dir.path(), 2);
        let cameras = test_cameras();
        let masks = BTreeMap::new();
        let gains: Vec<aurastitch_core::photometric::exposure::ImageGain> = Vec::new();
        let no_planes: Vec<BlendPlaneLayerInput> = Vec::new();
        let inputs = LayersExportInputs {
            project: &project,
            rendered_images: &images,
            cameras: &cameras,
            masks: &masks,
            gains: &gains,
            vignetting: None,
            localwarp: None,
            seam: None,
            blend_planes: &no_planes,
            blended: None,
            project_dir: dir.path(),
            out_dir: out.path(),
        };
        let options = LayersExportOptions {
            format: LayersExportFileFormat::Png,
            mode: LayersExportMode::Rgba,
            ..Default::default()
        };

        let manifest = write_layers_export(&inputs, &options).unwrap();

        assert_eq!(manifest.format, "png");
        assert_eq!(manifest.layers_mode, "rgba");
        for layer in &manifest.layers {
            assert_eq!(layer.rgb, layer.alpha, "png/rgba shares one file");
            assert_eq!(layer.rgb_pixel_format.as_deref(), Some("rgba8"));
            assert!(out.path().join(&layer.rgb).is_file());
        }
    }

    #[test]
    fn include_masks_copies_and_hashes_mask_files() {
        let dir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let mut project = test_project(dir.path());
        let mut mask = image::RgbaImage::new(64, 32);
        mask.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        mask.save(dir.path().join("mask0.png")).unwrap();
        project.masks.insert(
            0,
            MaskRefV1 {
                path: std::path::PathBuf::from("mask0.png"),
                content_hash: None,
                width: Some(64),
                height: Some(32),
            },
        );
        let images = loaded_images(dir.path(), 2);
        let cameras = test_cameras();
        let masks = BTreeMap::new();
        let gains: Vec<aurastitch_core::photometric::exposure::ImageGain> = Vec::new();
        let no_planes: Vec<BlendPlaneLayerInput> = Vec::new();
        let inputs = LayersExportInputs {
            project: &project,
            rendered_images: &images,
            cameras: &cameras,
            masks: &masks,
            gains: &gains,
            vignetting: None,
            localwarp: None,
            seam: None,
            blend_planes: &no_planes,
            blended: None,
            project_dir: dir.path(),
            out_dir: out.path(),
        };
        let options = LayersExportOptions {
            include_masks: true,
            ..Default::default()
        };

        let manifest = write_layers_export(&inputs, &options).unwrap();

        assert_eq!(manifest.masks.len(), 1);
        let entry = &manifest.masks[0];
        assert_eq!(entry.image_id, 0);
        // compute_mask_hash returns a bare sha256 hex digest.
        let mh = entry.mask_hash.as_deref().unwrap_or("");
        assert_eq!(mh.len(), 64);
        assert!(mh.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(out.path().join(&entry.path).is_file());
    }

    fn flat_plane(w: u32, h: u32, rgb: [u8; 3]) -> image::RgbaImage {
        image::RgbaImage::from_pixel(w, h, image::Rgba([rgb[0], rgb[1], rgb[2], 255]))
    }

    #[test]
    fn blend_plane_layers_emit_names_and_standalone_identical_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let project = test_project(dir.path());
        let images = loaded_images(dir.path(), 2);
        let cameras = test_cameras();
        let masks = BTreeMap::new();
        let gains: Vec<aurastitch_core::photometric::exposure::ImageGain> = Vec::new();
        // Synthetic two-group fixture: two planes (dark group first, like the
        // pipeline's exposure-level ordering), full canvas 64x32.
        let planes = vec![
            BlendPlaneLayerInput {
                plane_index: 0,
                hdr: false,
                source_image_ids: vec![1],
                rgba: flat_plane(64, 32, [20, 20, 200]),
            },
            BlendPlaneLayerInput {
                plane_index: 1,
                hdr: false,
                source_image_ids: vec![0],
                rgba: flat_plane(64, 32, [200, 20, 20]),
            },
        ];
        let inputs = LayersExportInputs {
            project: &project,
            rendered_images: &images,
            cameras: &cameras,
            masks: &masks,
            gains: &gains,
            vignetting: None,
            localwarp: None,
            seam: None,
            blend_planes: &planes,
            blended: None,
            project_dir: dir.path(),
            out_dir: out.path(),
        };

        let manifest = write_layers_export(&inputs, &LayersExportOptions::default()).unwrap();

        assert_eq!(manifest.blend_planes.len(), 2);
        for (expected_index, entry) in manifest.blend_planes.iter().enumerate() {
            // Layer names carry the zero-based plane index.
            assert_eq!(
                entry.name,
                format!("Exposure {}", expected_index + 1),
                "layer name follows the template"
            );
            assert_eq!(entry.plane_index, expected_index as u32);
            assert!(!entry.hdr);
            assert_eq!(entry.rgb_width, Some(64));
            assert_eq!(entry.rgb_height, Some(32));
            assert_eq!(entry.rgb_pixel_format.as_deref(), Some("rgba8"));
            assert_eq!(entry.rgb, entry.alpha, "single RGBA file per plane");
            assert_eq!(
                entry.rgb,
                format!("blend_plane_{expected_index:03}.tif"),
                "deterministic plane file naming"
            );
            let path = out.path().join(&entry.rgb);
            assert!(path.is_file(), "missing {}", path.display());
            let hash = entry.rgb_pixel_hash.as_deref().unwrap();
            assert_eq!(hash.len(), 64);
        }
        assert_eq!(
            manifest.blend_planes[0].source_image_ids,
            vec![1],
            "darkest exposure group first"
        );

        // A plane must be byte-identical to the same content written through
        // the standalone `_exposure_<n>.tif` plane writer.
        let standalone = tempfile::tempdir().unwrap();
        let standalone_path = standalone.path().join("pano_exposure_1.tif");
        aurastitch_core::blend_planes::write_blend_plane_tiff(&standalone_path, &planes[0].rgba)
            .unwrap();
        let bundled = std::fs::read(out.path().join(&manifest.blend_planes[0].rgb)).unwrap();
        let standalone_bytes = std::fs::read(&standalone_path).unwrap();
        assert_eq!(
            bundled, standalone_bytes,
            "plane bytes match the standalone emission"
        );

        // Manifest on disk round-trips with the plane entries.
        let raw = std::fs::read(out.path().join("manifest.json")).unwrap();
        let parsed: layers_manifest::LayersManifestV1 = serde_json::from_slice(&raw).unwrap();
        assert_eq!(parsed.blend_planes, manifest.blend_planes);
        let jsx = crate::layers_bridge_photoshop::photoshop_bridge_jsx_v1(&parsed).unwrap();
        assert!(jsx.contains("'Exposure 1'"), "{jsx}");
        assert!(jsx.contains("'Exposure 2'"), "{jsx}");

        // Plane-layer content: the bundled plane files decode back to the
        // synthetic two-group fixture's per-group colors with full coverage
        // alpha (plane 0 = dark group [20,20,200], plane 1 = [200,20,20]).
        for (entry, rgb) in manifest
            .blend_planes
            .iter()
            .zip([[20, 20, 200], [200, 20, 20]])
        {
            let decoded = image::open(out.path().join(&entry.rgb)).unwrap().to_rgba8();
            assert_eq!(decoded.dimensions(), (64, 32));
            let px = decoded.get_pixel(32, 16).0;
            assert_eq!(&px[..3], &rgb, "plane {} center color", entry.name);
            assert_eq!(px[3], 255, "plane {} coverage alpha", entry.name);
            // The manifest pixel hash matches the decoded content.
            let hash = crate::interop_pixel_hash::hash_rgba8_v1(64, 32, decoded.as_raw());
            assert_eq!(entry.rgb_pixel_hash.as_deref(), Some(hash.as_str()));
        }

        // Determinism: a second identical export into a fresh directory
        // produces byte-identical manifest bytes (no timestamps, stable
        // ordering, stable hashes).
        let out2 = tempfile::tempdir().unwrap();
        let inputs2 = LayersExportInputs {
            project: &project,
            rendered_images: &images,
            cameras: &cameras,
            masks: &masks,
            gains: &gains,
            vignetting: None,
            localwarp: None,
            seam: None,
            blend_planes: &planes,
            blended: None,
            project_dir: dir.path(),
            out_dir: out2.path(),
        };
        let manifest2 = write_layers_export(&inputs2, &LayersExportOptions::default()).unwrap();
        assert_eq!(
            serde_json::to_vec_pretty(&manifest2).unwrap(),
            serde_json::to_vec_pretty(&manifest).unwrap(),
            "manifest bytes are deterministic across runs"
        );
    }

    #[test]
    fn blend_plane_layer_dimension_mismatch_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let project = test_project(dir.path());
        let images = loaded_images(dir.path(), 2);
        let cameras = test_cameras();
        let masks = BTreeMap::new();
        let gains: Vec<aurastitch_core::photometric::exposure::ImageGain> = Vec::new();
        // Full-canvas plane (64x32) with a downscaled export canvas (32x16):
        // rejected instead of silently resizing.
        let planes = vec![BlendPlaneLayerInput {
            plane_index: 0,
            hdr: false,
            source_image_ids: vec![0],
            rgba: flat_plane(64, 32, [0, 0, 0]),
        }];
        let inputs = LayersExportInputs {
            project: &project,
            rendered_images: &images,
            cameras: &cameras,
            masks: &masks,
            gains: &gains,
            vignetting: None,
            localwarp: None,
            seam: None,
            blend_planes: &planes,
            blended: None,
            project_dir: dir.path(),
            out_dir: out.path(),
        };
        let options = LayersExportOptions {
            downscale: 2,
            ..Default::default()
        };
        let err = write_layers_export(&inputs, &options)
            .unwrap_err()
            .to_string();
        assert!(err.contains("require the plane rendered at"), "{err}");
    }
}
