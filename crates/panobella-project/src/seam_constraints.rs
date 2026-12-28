//! Painted seam constraints (ADR-0032): schema, PNG sidecar and the pin field the
//! seam solver reads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

use crate::PanobellaProjectV1;

/// In-memory authored seam-constraint raster (canvas space).
///
/// Row-major over `canvas_width x canvas_height`. Values are pin codes, not
/// labels: `0` = unconstrained, `v >= 1` pins the canvas pixel to image index
/// `v - 1` (the `+1` offset keeps image 0 from colliding with "free").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeamConstraintRasterV1 {
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub pins: Vec<u16>,
}

/// Sidecar asset reference for a seam-constraint raster. Same shape as
/// [`crate::MaskRefV1`] (content-addressed PNG under `assets/`, project-relative).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeamConstraintLayerRefV1 {
    pub path: PathBuf,
    #[serde(default)]
    pub content_hash: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

/// Paint-based hard seam constraints (ADR-0032).
///
/// Constraints are solve-affecting project state for the *seam stage only*,
/// mirroring the ADR-0006 discipline: they are never part of
/// [`crate::camera_solution_inputs_hash`] (seam constraints never affect bundle
/// adjustment, so stored camera solutions stay valid across constraint
/// edits) and they invalidate the seam cache through the seam key's
/// constraint hash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeamConstraintsV1 {
    /// Canvas the stroke raster was authored against:
    /// `EditorState::base_size()` at paint time.
    pub canvas_width: u32,
    pub canvas_height: u32,
    /// Sidecar asset under `assets/`, project-relative.
    pub layer: SeamConstraintLayerRefV1,
    /// Which image each pin in the sidecar means now, for a project whose
    /// images were renumbered since it was painted. Pins of images that are
    /// missing here are free. Absent: the pins hold as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_map: Option<BTreeMap<u32, u32>>,
}

impl SeamConstraintsV1 {
    pub(crate) fn remap_images(&mut self, old_to_new: &BTreeMap<u32, u32>) {
        self.image_map = Some(match self.image_map.take() {
            Some(map) => map
                .into_iter()
                .filter_map(|(painted, now)| Some((painted, *old_to_new.get(&now)?)))
                .collect(),
            None => old_to_new.clone(),
        });
    }
}

/// Canonical content hash of a seam-constraint raster (mirrors
/// [`crate::compute_mask_hash`]): dims as LE u32 followed by the row-major pin
/// values as LE u16.
pub fn compute_seam_constraint_hash(canvas_width: u32, canvas_height: u32, pins: &[u16]) -> String {
    let mut hasher = sha2::Sha256::new();
    hasher.update(canvas_width.to_le_bytes());
    hasher.update(canvas_height.to_le_bytes());
    for v in pins {
        hasher.update(v.to_le_bytes());
    }
    hex::encode(hasher.finalize())
}

/// Write a seam-constraint raster as a content-addressed sidecar PNG next to
/// the mask assets (R = low byte, G = high byte of the pin value V; B
/// reserved as 0; V = 0 means unconstrained, V = label + 1 pins to image
/// index V - 1). Returns the project-facing [`SeamConstraintsV1`].
pub fn write_seam_constraint_asset_png(
    project_dir: &Path,
    raster: &SeamConstraintRasterV1,
) -> anyhow::Result<SeamConstraintsV1> {
    if raster.pins.len() != raster.canvas_width as usize * raster.canvas_height as usize {
        anyhow::bail!(
            "seam constraint raster size mismatch: {} pins for {}x{}",
            raster.pins.len(),
            raster.canvas_width,
            raster.canvas_height
        );
    }
    let assets = project_dir.join("assets");
    std::fs::create_dir_all(&assets).with_context(|| format!("create {}", assets.display()))?;

    let hash =
        compute_seam_constraint_hash(raster.canvas_width, raster.canvas_height, &raster.pins);
    let filename = format!(
        "seam_constraints_{}x{}_{}.png",
        raster.canvas_width, raster.canvas_height, hash
    );
    let rel = PathBuf::from("assets").join(filename);
    let abs = project_dir.join(&rel);

    let mut img = image::RgbImage::new(raster.canvas_width, raster.canvas_height);
    for y in 0..raster.canvas_height {
        for x in 0..raster.canvas_width {
            let i = (y as usize) * (raster.canvas_width as usize) + (x as usize);
            let v = raster.pins[i];
            img.put_pixel(x, y, image::Rgb([(v & 0xFF) as u8, (v >> 8) as u8, 0]));
        }
    }
    img.save(&abs)
        .with_context(|| format!("write {}", abs.display()))?;

    Ok(SeamConstraintsV1 {
        canvas_width: raster.canvas_width,
        canvas_height: raster.canvas_height,
        layer: SeamConstraintLayerRefV1 {
            path: rel,
            content_hash: Some(hash),
            width: Some(raster.canvas_width),
            height: Some(raster.canvas_height),
        },
        image_map: None,
    })
}

/// Decode a seam-constraint sidecar back into its authored canvas raster,
/// verifying declared dimensions and content hash, with the pins naming the
/// images by their present position. Deterministic: the decoded
/// values depend only on the file bytes and the reference metadata.
pub fn read_seam_constraint_asset_png(
    project_dir: &Path,
    constraints: &SeamConstraintsV1,
) -> anyhow::Result<SeamConstraintRasterV1> {
    let abs = {
        let rel = &constraints.layer.path;
        if rel.is_absolute() {
            rel.clone()
        } else {
            project_dir.join(rel)
        }
    };
    let img = panobella_core::input_guard::open_image(&abs)
        .with_context(|| format!("open {}", abs.display()))?;
    let img = img.to_rgb8();
    let (fw, fh) = (img.width(), img.height());
    if let (Some(w), Some(h)) = (constraints.layer.width, constraints.layer.height) {
        if fw != w || fh != h {
            anyhow::bail!(
                "seam constraint layer {} has wrong dimensions {fw}x{fh} expected {w}x{h}",
                constraints.layer.path.display()
            );
        }
    }
    if fw != constraints.canvas_width || fh != constraints.canvas_height {
        anyhow::bail!(
            "seam constraint layer {} has wrong dimensions {fw}x{fh} expected canvas {}x{}",
            constraints.layer.path.display(),
            constraints.canvas_width,
            constraints.canvas_height
        );
    }

    let mut pins = vec![0u16; fw as usize * fh as usize];
    for (i, p) in pins.iter_mut().enumerate() {
        let px = img.get_pixel((i as u32) % fw, (i as u32) / fw);
        *p = px[0] as u16 | ((px[1] as u16) << 8);
    }
    let hash = compute_seam_constraint_hash(fw, fh, &pins);
    // The content hash is the sidecar's identity contract (the app's writer
    // always records it); a layer without one cannot be verified, so it is
    // treated like any other corrupt sidecar — a hard error, never silently
    // loaded. Hand-edited/shared projects must re-save the layer through the
    // app to get a recorded hash.
    let Some(expected) = &constraints.layer.content_hash else {
        anyhow::bail!(
            "seam constraint layer {} has no recorded content hash; re-author or re-save the constraint layer to record one",
            constraints.layer.path.display()
        );
    };
    if &hash != expected {
        anyhow::bail!(
            "seam constraint layer {} content hash mismatch: file {hash} expected {expected}",
            constraints.layer.path.display()
        );
    }
    if let Some(map) = &constraints.image_map {
        for pin in pins.iter_mut().filter(|pin| **pin > 0) {
            *pin = map
                .get(&u32::from(*pin - 1))
                .and_then(|now| u16::try_from(now + 1).ok())
                .unwrap_or(0);
        }
    }
    Ok(SeamConstraintRasterV1 {
        canvas_width: fw,
        canvas_height: fh,
        pins,
    })
}

/// Materialize a project's authored seam constraints into the solver-facing
/// full-resolution pin field ([`panobella_core::seam::SeamConstraintsField`]).
///
/// Mapping (all nearest-neighbor, deterministic): authored canvas raster
/// (`canvas_width x canvas_height`) is resampled onto the current base canvas
/// (`editor.base_size()`), the current crop window selects the visible base
/// region 1:1, and the result is exactly the seam solve's output resolution
/// (`out_width x out_height`, which must equal `editor.output_size()`).
///
/// Recovery semantics: a missing sidecar drops the constraints cleanly
/// (`Ok(None)`); a present but corrupt sidecar (dimension or content-hash
/// mismatch) is a hard error so silent constraint loss cannot hide.
pub fn load_seam_constraints_field(
    project_dir: &Path,
    project: &PanobellaProjectV1,
    out_width: u32,
    out_height: u32,
) -> anyhow::Result<Option<panobella_core::seam::SeamConstraintsField>> {
    use panobella_core::seam::SeamConstraintsField;

    let Some(sc) = project.seam_constraints.as_ref() else {
        return Ok(None);
    };
    if !project_dir.join(&sc.layer.path).exists() {
        // Clean recovery: the constraints drop, the project still renders.
        return Ok(None);
    }
    let raster = read_seam_constraint_asset_png(project_dir, sc)?;

    let (base_w, base_h) = project.editor.base_size();
    if base_w == 0 || base_h == 0 || out_width == 0 || out_height == 0 {
        return Ok(None);
    }
    let (crop_x, crop_y) = project.editor.crop_offset();

    let mut pins = vec![0u16; out_width as usize * out_height as usize];
    for y in 0..out_height {
        // The seam map is at the visible output resolution, 1:1 with base
        // canvas pixels inside the crop window. The crop offsets are project
        // state and can be absurd in hand-edited files, so the offset adds
        // run in u64 and clamp — a wrapping u32 add would silently map pins
        // to the wrong canvas region.
        let by = ((crop_y as u64 + y as u64).min((base_h - 1) as u64)) as u32;
        let ay = (((by as u64) * (raster.canvas_height as u64)) / (base_h as u64)) as u32;
        let ay = ay.min(raster.canvas_height - 1);
        for x in 0..out_width {
            let bx = ((crop_x as u64 + x as u64).min((base_w - 1) as u64)) as u32;
            let ax = (((bx as u64) * (raster.canvas_width as u64)) / (base_w as u64)) as u32;
            let ax = ax.min(raster.canvas_width - 1);
            pins[(y as usize) * (out_width as usize) + (x as usize)] =
                raster.pins[(ay as usize) * (raster.canvas_width as usize) + (ax as usize)];
        }
    }
    Ok(Some(SeamConstraintsField {
        width: out_width,
        height: out_height,
        pins,
    }))
}

/// Resample an authored constraint raster onto a new base-canvas size
/// (ADR-0032 stroke semantics: the raster is canvas-pinned, so a
/// canvas-size change rescales existing strokes proportionally instead of
/// dropping them). Deterministic nearest-neighbor with the same floor mapping
/// as [`load_seam_constraints_field`]; identity at equal dimensions.
pub fn resample_seam_constraint_raster(
    raster: &SeamConstraintRasterV1,
    new_width: u32,
    new_height: u32,
) -> SeamConstraintRasterV1 {
    let mut pins = vec![0u16; new_width as usize * new_height as usize];
    if raster.canvas_width == 0
        || raster.canvas_height == 0
        || new_width == 0
        || new_height == 0
        || raster.pins.len() != raster.canvas_width as usize * raster.canvas_height as usize
    {
        return SeamConstraintRasterV1 {
            canvas_width: new_width,
            canvas_height: new_height,
            pins,
        };
    }
    for y in 0..new_height {
        let sy = (((y as u64) * (raster.canvas_height as u64)) / (new_height as u64)) as u32;
        let sy = sy.min(raster.canvas_height - 1);
        for x in 0..new_width {
            let sx = (((x as u64) * (raster.canvas_width as u64)) / (new_width as u64)) as u32;
            let sx = sx.min(raster.canvas_width - 1);
            pins[(y as usize) * (new_width as usize) + (x as usize)] =
                raster.pins[(sy as usize) * (raster.canvas_width as usize) + (sx as usize)];
        }
    }
    SeamConstraintRasterV1 {
        canvas_width: new_width,
        canvas_height: new_height,
        pins,
    }
}
