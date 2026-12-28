//! Cache keys and stable digests for every pipeline stage. A key covers
//! exactly the inputs that change the stage's output; the version constants
//! in `lib.rs` are bumped when a stage's bytes change.

use super::*;

// Called only after image-identity refresh and post-decode verification. The
// ordered source identities and the exact options consumed by load_any_image
// define the detector inputs; bracket labels and unrelated project edits do not.
pub(crate) fn bracket_registration_key(
    project_dir: &Path,
    project: &aurastitch_project::AuraProjectV1,
    group: &[usize],
) -> Option<Vec<u8>> {
    let images: Vec<_> = group
        .iter()
        .map(|&i| project.images.get(i))
        .collect::<Option<_>>()?;
    if !images.iter().all(|image| {
        image.image.hash_algorithm == aurastitch_project::HASH_ALGORITHM_FULL_V2
            && image.image.content_hash.is_some()
            && image.image.hash_mtime.is_some()
            && image.image.hash_size.is_some()
    }) {
        return None;
    }
    let sources: Vec<_> = images
        .iter()
        .map(|image| (&image.image, &image.embedded_lens_profile))
        .collect();
    serde_json::to_vec(&(
        "bracket-registration-v1",
        project_dir,
        &project.photometric.raw_preprocess,
        sources,
    ))
    .ok()
}

/// Seam label-map cache envelope, version 2: 8-byte magic, `width` and
/// `height` (u32 LE), the run count (u64 LE), then `(length: u32 LE,
/// label: u16 LE)` runs in row-major order; runs never cross a row.
///
/// 2026-12-09 render-speed work: version 1 stored two bytes per output
/// pixel (89 MB for a 118 Mpx canvas), and a cold seam stage hashed those
/// bytes twice (cache metadata and the plugin run record) and wrote them
/// out — about 0.5 s on the critical path. Label maps are piecewise
/// constant, so the runs are a few hundred KB. Version 1 entries still
/// decode.
const SEAM_ENVELOPE_V1: &[u8; 8] = b"AUSEAM1\0";
const SEAM_ENVELOPE_V2: &[u8; 8] = b"AUSEAM2\0";

pub(crate) fn encode_seam_map(seam: &SeamMap) -> anyhow::Result<Vec<u8>> {
    use rayon::prelude::*;
    match seam {
        SeamMap::LabelMap {
            width,
            height,
            labels,
        } => {
            let len = (*width as usize).saturating_mul(*height as usize);
            if labels.len() != len {
                anyhow::bail!(
                    "invalid seam map: labels length {} does not match {width}x{height}",
                    labels.len()
                );
            }
            let row_runs: Vec<Vec<u8>> = if len == 0 {
                Vec::new()
            } else {
                labels
                    .par_chunks(*width as usize)
                    .map(|row| {
                        let mut runs = Vec::new();
                        let mut start = 0;
                        while start < row.len() {
                            let label = row[start];
                            let run = row[start..].iter().take_while(|&&l| l == label).count();
                            runs.extend_from_slice(&(run as u32).to_le_bytes());
                            runs.extend_from_slice(&label.to_le_bytes());
                            start += run;
                        }
                        runs
                    })
                    .collect()
            };
            let bytes: usize = row_runs.iter().map(Vec::len).sum();
            let mut out = Vec::with_capacity(24 + bytes);
            out.extend_from_slice(SEAM_ENVELOPE_V2);
            out.extend_from_slice(&width.to_le_bytes());
            out.extend_from_slice(&height.to_le_bytes());
            out.extend_from_slice(&((bytes / 6) as u64).to_le_bytes());
            for runs in row_runs {
                out.extend_from_slice(&runs);
            }
            Ok(out)
        }
    }
}

pub(crate) fn decode_seam_map(bytes: &[u8]) -> anyhow::Result<SeamMap> {
    if bytes.len() < 16 {
        anyhow::bail!("invalid seam map bytes: too short");
    }
    let width = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    let height = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
    let len = (width as usize).saturating_mul(height as usize);
    let labels = match &bytes[0..8] {
        m if m == SEAM_ENVELOPE_V2 => {
            if bytes.len() < 24 {
                anyhow::bail!("invalid seam map bytes: too short");
            }
            let runs = u64::from_le_bytes(bytes[16..24].try_into().unwrap());
            let expected = usize::try_from(runs)
                .ok()
                .and_then(|r| r.checked_mul(6))
                .and_then(|b| b.checked_add(24));
            if expected != Some(bytes.len()) {
                anyhow::bail!(
                    "invalid seam map bytes: {runs} runs do not fill {} bytes",
                    bytes.len()
                );
            }
            let mut labels = Vec::with_capacity(len);
            let mut column = 0usize;
            for run in bytes[24..].as_chunks::<6>().0 {
                let count = u32::from_le_bytes([run[0], run[1], run[2], run[3]]) as usize;
                let label = u16::from_le_bytes([run[4], run[5]]);
                if count == 0 || column + count > width as usize || labels.len() + count > len {
                    anyhow::bail!("invalid seam map bytes: run overflows its row");
                }
                labels.resize(labels.len() + count, label);
                column = (column + count) % width as usize;
            }
            if labels.len() != len {
                anyhow::bail!(
                    "invalid seam map bytes: runs cover {} of {len} pixels",
                    labels.len()
                );
            }
            labels
        }
        m if m == SEAM_ENVELOPE_V1 => {
            let expected = 16usize.saturating_add(len.saturating_mul(2));
            if bytes.len() != expected {
                anyhow::bail!(
                    "invalid seam map bytes: got {} expected {expected} for {width}x{height}",
                    bytes.len()
                );
            }
            bytes[16..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&v| u16::from_le_bytes(v))
                .collect()
        }
        _ => anyhow::bail!("invalid seam map bytes: unrecognized envelope (pre-magic or corrupt)"),
    };
    Ok(SeamMap::LabelMap {
        width,
        height,
        labels,
    })
}

pub(crate) fn encode_mask_map(masks: &BTreeMap<u32, MaskImage>) -> anyhow::Result<Vec<u8>> {
    // Simple deterministic binary envelope:
    // [u32 count]
    // repeated: [u32 image_id][u32 width][u32 height][u32 values_len][values bytes]
    let mut out = Vec::new();
    out.extend_from_slice(&(masks.len() as u32).to_le_bytes());
    for (&id, m) in masks {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&m.width.to_le_bytes());
        out.extend_from_slice(&m.height.to_le_bytes());
        out.extend_from_slice(&(m.values.len() as u32).to_le_bytes());
        out.extend_from_slice(&m.values);
    }
    Ok(out)
}

pub(crate) fn decode_mask_map(bytes: &[u8]) -> anyhow::Result<BTreeMap<u32, MaskImage>> {
    if bytes.len() < 4 {
        anyhow::bail!("invalid mask map bytes: too short");
    }
    let mut off = 0usize;
    let read_u32 = |bytes: &[u8], off: &mut usize| -> anyhow::Result<u32> {
        if (*off).saturating_add(4) > bytes.len() {
            anyhow::bail!("invalid mask map bytes: truncated");
        }
        let v = u32::from_le_bytes(bytes[*off..*off + 4].try_into().unwrap());
        *off += 4;
        Ok(v)
    };

    let count = read_u32(bytes, &mut off)? as usize;
    let mut out = BTreeMap::new();
    for _ in 0..count {
        let id = read_u32(bytes, &mut off)?;
        let w = read_u32(bytes, &mut off)?;
        let h = read_u32(bytes, &mut off)?;
        let len = read_u32(bytes, &mut off)? as usize;
        if off.saturating_add(len) > bytes.len() {
            anyhow::bail!("invalid mask map bytes: truncated payload");
        }
        let values = bytes[off..off + len].to_vec();
        off += len;
        let m = MaskImage::new(w, h, values)
            .map_err(|e| anyhow::anyhow!("invalid cached mask map entry id={id}: {e}"))?;
        out.insert(id, m);
    }
    if off != bytes.len() {
        anyhow::bail!("invalid mask map bytes: trailing data");
    }
    Ok(out)
}

pub(crate) fn stable_json_bytes<T: serde::Serialize>(v: &T) -> anyhow::Result<Vec<u8>> {
    serde_json::to_vec(v).context("serialize for key")
}

pub(crate) fn stable_json_sha256_hex<T: serde::Serialize>(v: &T) -> anyhow::Result<String> {
    use sha2::Digest as _;
    let bytes = stable_json_bytes(v)?;
    let mut h = sha2::Sha256::new();
    h.update(&bytes);
    Ok(hex::encode(h.finalize()))
}

pub(crate) fn sha256_hex_bytes(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

pub(crate) fn pixel_sig_sha256_hex(img: &image::DynamicImage) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(img.width().to_le_bytes());
    h.update(img.height().to_le_bytes());
    match img {
        image::DynamicImage::ImageRgb32F(rgb32f) => {
            for v in rgb32f.as_raw() {
                h.update(v.to_le_bytes());
            }
        }
        _ => {
            let rgba = img.to_rgba8();
            h.update(rgba.as_raw());
        }
    }
    hex::encode(h.finalize())
}

pub(crate) fn image_sig_for_key(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
) -> anyhow::Result<Vec<(u32, String)>> {
    // The stored content hash identifies the FILE bytes, but every consumer
    // of these signatures keys caches over DECODED pixels — and the decode
    // depends on `photometric.raw_preprocess` and per-image embedded lens
    // profiles. Folding them in here (once, for all keys) stops a RAW NR/CA
    // or lens-profile edit from reusing stale observations/exposure/
    // vignetting/CA entries.
    let decode_sig = format!(
        "decode:wb-v2:{}|profiles:{}",
        serde_json::to_string(&project.photometric.raw_preprocess)
            .unwrap_or_else(|_| "?".to_string()),
        project
            .images
            .iter()
            .map(|i| {
                serde_json::to_string(&i.embedded_lens_profile).unwrap_or_else(|_| "?".to_string())
            })
            .collect::<Vec<_>>()
            .join(",")
    );
    let mut out: Vec<(u32, String)> = Vec::with_capacity(project.images.len());
    for (idx, info) in project.images.iter().enumerate() {
        let mut sig = if let Some(h) = info.image.content_hash.as_deref() {
            format!("{h}|{decode_sig}")
        } else {
            let img = images
                .get(idx)
                .ok_or_else(|| anyhow::anyhow!("missing decoded image {idx}"))?;
            format!("pixels:{}|{}", pixel_sig_sha256_hex(img), decode_sig)
        };
        if let Some(version) = image_decode_version(project, idx) {
            sig.push('|');
            sig.push_str(version);
        }
        if let Some(curve) = response_curve_sig(project, idx)? {
            sig.push('|');
            sig.push_str(&curve);
        }
        out.push((info.id, sig));
    }
    Ok(out)
}

/// The response curve a merge workflow decodes an unbracketed image through,
/// with the input transfer it reads the samples by. A merged bracket names
/// its members' curves in its synthetic content hash instead.
fn response_curve_sig(
    project: &aurastitch_project::AuraProjectV1,
    index: usize,
) -> anyhow::Result<Option<String>> {
    if project.photometric.hdr_workflow == aurastitch_core::hdr::HdrWorkflow::None
        || project.images[index].image.hash_algorithm == "synthetic-bracket"
    {
        return Ok(None);
    }
    project
        .effective_response_curve_asset_for_image(index as u32)
        .map(|curve| {
            Ok(format!(
                "curve:{}:{}",
                curve.payload_hash()?,
                project.output.input_assume
            ))
        })
        .transpose()
}

/// Record that the decoded images were changed in place, so every later key
/// follows the pixels the stage really receives and not just the file.
/// Images without a content hash are keyed on those pixels anyway.
pub(crate) fn mark_images_changed(
    project: &mut aurastitch_project::AuraProjectV1,
    step: &str,
    sig: &str,
) {
    for image in &mut project.images {
        if let Some(hash) = &mut image.image.content_hash {
            hash.push_str(&format!("|{step}:{sig}"));
        }
    }
}

pub(crate) fn key_with_prefix(prefix: &str, version: &str, payload: &[u8]) -> CacheKey {
    let mut buf = Vec::with_capacity(prefix.len() + version.len() + payload.len() + 2);
    buf.extend_from_slice(prefix.as_bytes());
    buf.push(0);
    buf.extend_from_slice(version.as_bytes());
    buf.push(0);
    buf.extend_from_slice(payload);
    CacheKey::from_bytes(&buf)
}

pub(crate) fn json_changed<T: serde::Serialize>(before: &T, after: &T) -> bool {
    serde_json::to_vec(before).ok() != serde_json::to_vec(after).ok()
}

/// True when any per-image photometric field (WB offsets, exposure gains,
/// exposure value, photometric groups) changed between two image lists.
pub(crate) fn images_photometric_changed(
    before: &[aurastitch_project::ProjectImageV1],
    after: &[aurastitch_project::ProjectImageV1],
) -> bool {
    before.len() == after.len()
        && before.iter().zip(after.iter()).any(|(b, a)| {
            b.wb_kelvin_offset != a.wb_kelvin_offset
                || b.wb_tint_offset != a.wb_tint_offset
                || b.wb_group_id != a.wb_group_id
                || b.exposure_gain_rgb != a.exposure_gain_rgb
                || b.exposure_value != a.exposure_value
                || b.exposure_group_id != a.exposure_group_id
        })
}

/// True when the decoded pixels change: every stage is keyed on them.
pub(crate) fn decoded_images_changed(
    before: &aurastitch_project::AuraProjectV1,
    after: &aurastitch_project::AuraProjectV1,
) -> bool {
    let (b, a) = (&before.photometric, &after.photometric);
    // Merging a bracket reads the exposures and the clipping threshold.
    let merges = a.hdr_workflow != aurastitch_core::hdr::HdrWorkflow::None;
    before.images.len() != after.images.len()
        || before.images.iter().zip(&after.images).any(|(b, a)| {
            b.image.content_hash != a.image.content_hash
                || b.bracket_id != a.bracket_id
                || (merges && b.exposure_value != a.exposure_value)
                || json_changed(&b.embedded_lens_profile, &a.embedded_lens_profile)
        })
        || json_changed(&b.raw_preprocess, &a.raw_preprocess)
        || b.hdr_workflow != a.hdr_workflow
        || (merges
            && (b.hdr_raw_motion_rejection != a.hdr_raw_motion_rejection
                || b.saturation_threshold != a.saturation_threshold))
        || b.response != a.response
        || before.output.input_assume != after.output.input_assume
        || before.response_curves != after.response_curves
        || json_changed(&before.image_response_curves, &after.image_response_curves)
        || json_changed(
            &before.lens_group_response_curves,
            &after.lens_group_response_curves,
        )
}

/// True when any alignment-affecting project input changed: stitch mode, the
/// images taking part, control points, lens assignment and metadata, viewpoint
/// flags, solve options, stored or locked poses, rig, stereo, metadata
/// placement, straightening lines.
pub(crate) fn alignment_inputs_changed(
    before: &aurastitch_project::AuraProjectV1,
    after: &aurastitch_project::AuraProjectV1,
) -> bool {
    before.stitch_mode != after.stitch_mode
        || before.control_points != after.control_points
        || before.images.len() != after.images.len()
        || before.images.iter().zip(&after.images).any(|(b, a)| {
            b.enabled != a.enabled
                || b.viewpoint_correction != a.viewpoint_correction
                || b.lens_group_id != a.lens_group_id
                || b.exif != a.exif
        })
        || json_changed(&before.optimize, &after.optimize)
        || json_changed(&before.lens_groups, &after.lens_groups)
        || json_changed(&before.camera_solution, &after.camera_solution)
        || json_changed(
            &before.straighten_constraints,
            &after.straighten_constraints,
        )
        || json_changed(&before.rig, &after.rig)
        || json_changed(&before.stereo, &after.stereo)
        || json_changed(&before.metadata_placement, &after.metadata_placement)
        || json_changed(&before.sequence, &after.sequence)
}

pub(crate) fn key_for_observations(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
) -> anyhow::Result<CacheKey> {
    #[derive(serde::Serialize)]
    struct SeqLockInputs<'a> {
        // Only fields that affect observation schema generation.
        enabled: bool,
        lock: &'a aurastitch_project::SequenceLockPolicyV1,
        #[serde(skip_serializing_if = "Option::is_none")]
        alignment_lock_version: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        alignment_cameras: Option<&'a [aurastitch_project::SequenceCameraSeedV1]>,
    }

    #[derive(serde::Serialize)]
    struct Inputs<'a> {
        // Important: observations depend on image content (feature detection / matching).
        // Use project-provided content hashes when available; otherwise fall back to a deterministic
        // pixel digest of the decoded images.
        image_sigs: Vec<(u32, String)>,
        sizes: Vec<(u32, u32)>,
        cps: Option<&'a aurastitch_core::control_points::ControlPoints>,
        exif: Vec<Option<&'a aurastitch_core::exif::ExifSummary>>,
        optimize: Option<&'a aurastitch_project::ProjectOptimizeV1>,
        lens_groups: &'a [aurastitch_core::lens::LensGroup],
        lens_group_ids: Vec<Option<&'a str>>,
        rig: Option<&'a aurastitch_project::ProjectRigV1>,
        #[serde(skip_serializing_if = "Option::is_none")]
        sequence: Option<SeqLockInputs<'a>>,
        // Everything below feeds the observation schema (viewpoint_images,
        // stereo pair seeds, metadata-placement priors) and must invalidate
        // the cached observations when it changes.
        viewpoint_image_ids: Vec<u32>,
        stereo: Option<&'a aurastitch_project::StereoSettingsV1>,
        metadata_placement: &'a aurastitch_project::metadata_placement::MetadataPlacementSettingsV1,
        camera_solution: Option<&'a aurastitch_core::observations::schema::ProjectCameraSolutionV1>,
    }
    let sizes: Vec<(u32, u32)> = images.iter().map(|i| (i.width(), i.height())).collect();

    let image_sigs = image_sig_for_key(project, images)?;

    let sequence = project.sequence.as_ref().and_then(|s| {
        if !s.enabled {
            return None;
        }
        let (ver, cams) = s
            .alignment_lock
            .as_ref()
            .map(|l| (Some(l.version), Some(l.cameras.as_slice())))
            .unwrap_or((None, None));
        Some(SeqLockInputs {
            enabled: true,
            lock: &s.lock,
            alignment_lock_version: ver,
            alignment_cameras: cams,
        })
    });
    let payload = stable_json_bytes(&Inputs {
        image_sigs,
        sizes,
        cps: project.control_points.as_ref(),
        exif: project.images.iter().map(|i| i.exif.as_ref()).collect(),
        optimize: project.optimize.as_ref(),
        lens_groups: &project.lens_groups,
        lens_group_ids: project
            .images
            .iter()
            .map(|i| i.lens_group_id.as_deref())
            .collect(),
        rig: project.rig.as_ref(),
        sequence,
        viewpoint_image_ids: project
            .images
            .iter()
            .filter(|i| i.viewpoint_correction)
            .map(|i| i.id)
            .collect(),
        stereo: project.stereo.as_ref(),
        metadata_placement: &project.metadata_placement,
        camera_solution: project.camera_solution.as_ref(),
    })?;
    // v4: a sequence's lens lock locks the focals.
    Ok(key_with_prefix("obs", "observations:ransac-v4", &payload))
}

pub(crate) fn key_for_ba(
    obs: &aurastitch_core::observations::schema::ObservationsV2,
    backend: &aurastitch_core::ba_backend::BaBackend,
) -> anyhow::Result<CacheKey> {
    #[derive(serde::Serialize)]
    struct Inputs<'a> {
        obs: &'a aurastitch_core::observations::schema::ObservationsV2,
        backend: String,
        // Solver world-frame version: the y-up fix (ADR-0011) changed the
        // meaning of the solved rotations, so pre-fix cache entries must
        // never be reused (they render vertically flipped).
        solver_frame: &'a str,
        // Escape hatch (ba/v2_solver.rs reads AURASTITCH_DISABLE_LM_POLISH at solve
        // time): the env toggle changes the solve result, so it changes the
        // key — otherwise a cached polish-on solve is served while the
        // polish is disabled (and vice versa).
        lm_polish_disabled: bool,
    }
    let backend_s = match backend {
        aurastitch_core::ba_backend::BaBackend::InProcess => "in-process".to_string(),
        aurastitch_core::ba_backend::BaBackend::Noop => "noop".to_string(),
        aurastitch_core::ba_backend::BaBackend::ExternalProcess { cmd, timeout_ms } => {
            format!("external:{:?}:{timeout_ms}", cmd)
        }
    };
    let payload = stable_json_bytes(&Inputs {
        obs,
        backend: backend_s,
        solver_frame: BA_SOLVER_FRAME,
        lm_polish_disabled: std::env::var_os("AURASTITCH_DISABLE_LM_POLISH").is_some(),
    })?;
    let solver = if matches!(backend, aurastitch_core::ba_backend::BaBackend::InProcess)
        && rotation_focals_locked(obs)
    {
        "ba:locked-focal-v1"
    } else {
        // v4: the focal-sweep solve runs the ADR-0049 global refinement. v5: it
        // refines rescued solves too; appended images inherit distortion. v6:
        // rig stations are chained, the sweep has to beat the hinted focal.
        "ba:lm-v6"
    };
    Ok(key_with_prefix("ba", solver, &payload))
}

/// Content identity, RAW preprocessing and the threshold are already in
/// the stage keys. Record which sources use sensor flags and their convention.
pub(crate) fn sensor_clipping_for_key(
    maps: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
) -> Vec<bool> {
    if maps.iter().all(Option::is_none) {
        Vec::new()
    } else {
        maps.iter().map(Option::is_some).collect()
    }
}

pub(crate) fn key_for_exposure(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    cameras: &[aurastitch_core::types::CameraPose],
    masks: &BTreeMap<u32, MaskImage>,
    sensor_clipping: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
) -> anyhow::Result<CacheKey> {
    #[derive(serde::Serialize)]
    struct Inputs<'a> {
        exposure_comp: &'a str,
        exposure_mode: &'a str,
        projection: aurastitch_core::types::Projection,
        cameras: &'a [aurastitch_core::types::CameraPose],
        masks: Vec<(u32, String)>,
        image_sigs: Vec<(u32, String)>,
        exposure_group_ids: Vec<(u32, String)>,
        wb_kelvin: u32,
        wb_tint: f32,
        wb_group_ids: Vec<(u32, String)>,
        per_image_white_balance: Vec<(u32, i32, f32)>,
        // Inputs that directly affect compute_gains; they MUST be part of the key
        // (regression: stale ExposureResult was served when only these changed).
        exposure_reference_id: Option<u32>,
        per_image_exposure_gains: Vec<(u32, [f32; 3])>,
        photometric_excluded_images: Option<&'a [u32]>,
        input_assume: &'a str,
        // Near-saturation sampler exclusion.
        saturation_threshold: f64,
        // Input response mode ("srgb" | "emor"): in "emor" mode the exposure
        // solve seeds the joint response fit, so its gains feed another
        // stage and must invalidate it.
        response_mode: &'a str,
        viewpoint_plane_axis: &'a str,
        // Sensor-space clipping convention; empty for
        // non-RAW projects so their keys stay byte-identical.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        sensor_clipping_v1: Vec<bool>,
        // Translated-camera sampling convention: the
        // correspondence ray origin moved for translated cameras; omitted
        // (false) so non-translated keys stay byte-identical.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        translated_sampling: bool,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        as_shot_white_balance: bool,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        developed_reference: bool,
    }
    let mut mask_hashes = Vec::new();
    for (id, m) in masks {
        mask_hashes.push((*id, aurastitch_project::compute_mask_hash(m)));
    }
    let image_sigs = image_sig_for_key(project, images)?;
    let exposure_group_ids = project
        .images
        .iter()
        .filter_map(|i| i.exposure_group_id.as_ref().map(|g| (i.id, g.clone())))
        .collect();
    let wb_group_ids = project
        .images
        .iter()
        .filter_map(|i| i.wb_group_id.as_ref().map(|g| (i.id, g.clone())))
        .collect();
    let per_image_white_balance = project
        .images
        .iter()
        .map(|i| (i.id, i.wb_kelvin_offset, i.wb_tint_offset))
        .collect();
    let per_image_exposure_gains = project
        .images
        .iter()
        .filter_map(|i| i.exposure_gain_rgb.map(|g| (i.id, g)))
        .collect();
    let payload = stable_json_bytes(&Inputs {
        exposure_comp: project.photometric.exposure_comp.as_str(),
        exposure_mode: project.photometric.exposure_mode.as_str(),
        projection: project.editor.projection,
        cameras,
        masks: mask_hashes,
        image_sigs,
        exposure_group_ids,
        wb_kelvin: project.photometric.wb_kelvin,
        wb_tint: project.photometric.wb_tint,
        wb_group_ids,
        per_image_white_balance,
        exposure_reference_id: project.photometric.exposure_reference_id,
        per_image_exposure_gains,
        photometric_excluded_images: project.photometric.excluded_images.as_deref(),
        input_assume: project.output.input_assume.as_str(),
        saturation_threshold: project.photometric.saturation_threshold,
        response_mode: project.photometric.response.as_str(),
        viewpoint_plane_axis: project
            .optimize
            .as_ref()
            .map(|o| o.viewpoint_plane_axis.as_str())
            .unwrap_or("z"),
        sensor_clipping_v1: sensor_clipping_for_key(sensor_clipping),
        translated_sampling: any_camera_translated(cameras),
        as_shot_white_balance: project.photometric.wb_kelvin
            == aurastitch_core::photometric::white_balance::WhiteBalanceParams::AS_SHOT_KELVIN,
        developed_reference: use_developed_exposure_reference(project, images),
    })?;
    Ok(key_with_prefix("exp", EXPOSURE_V2, &payload))
}

pub(crate) fn key_for_vignetting(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    cameras: &[aurastitch_core::types::CameraPose],
    masks: &BTreeMap<u32, MaskImage>,
    sensor_clipping: &[Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>],
    exposure: &ExposureResult,
    obs_schema: &aurastitch_core::observations::schema::ObservationsV2,
) -> anyhow::Result<CacheKey> {
    #[derive(serde::Serialize)]
    struct Inputs<'a> {
        vignetting: &'a str,
        terms: u8,
        lambda: f64,
        // Shape regularizers + sampler saturation exclusion (corrections
        // item 5); they change the solve output, so they must be in the key.
        anchor_weight: f64,
        smoothness_weight: f64,
        monotone_weight: f64,
        endlimit: f64,
        endlimit_weight: f64,
        saturation_threshold: f64,
        cameras: &'a [aurastitch_core::types::CameraPose],
        masks: Vec<(u32, String)>,
        edges_used: &'a [(usize, usize)],
        gains: &'a [aurastitch_core::photometric::exposure::ImageGain],
        input_assume: &'a str,
        image_lens_group_ids: &'a [String],
        image_sigs: Vec<(u32, String)>,
        // The correspondence sampler resolves world directions through the
        // viewpoint plane axis; only translated-camera projects see a
        // result change, but the axis is part of the sampler inputs.
        viewpoint_plane_axis: &'a str,
        // Sensor-space clipping convention; empty for
        // non-RAW projects so their keys stay byte-identical.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        sensor_clipping_v1: Vec<bool>,
        // Translated-camera sampling convention; omitted
        // (false) so non-translated keys stay byte-identical.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        translated_sampling: bool,
    }
    let optimize = project.optimize.clone().unwrap_or_default();
    let mut mask_hashes = Vec::new();
    for (id, m) in masks {
        mask_hashes.push((*id, aurastitch_project::compute_mask_hash(m)));
    }
    let image_sigs = image_sig_for_key(project, images)?;
    let payload = stable_json_bytes(&Inputs {
        vignetting: project
            .optimize
            .as_ref()
            .map_or("auto", |o| o.vignetting.as_str()),
        terms: optimize.vignetting_terms,
        lambda: optimize.vignetting_lambda,
        anchor_weight: optimize.vignetting_anchor_weight,
        smoothness_weight: optimize.vignetting_smoothness_weight,
        monotone_weight: optimize.vignetting_monotone_weight,
        endlimit: optimize.vignetting_endlimit,
        endlimit_weight: optimize.vignetting_endlimit_weight,
        saturation_threshold: project.photometric.saturation_threshold,
        cameras,
        masks: mask_hashes,
        edges_used: &exposure.edges_used,
        gains: &exposure.gains,
        input_assume: project.output.input_assume.as_str(),
        image_lens_group_ids: &obs_schema.image_lens_group_ids,
        image_sigs,
        viewpoint_plane_axis: optimize.viewpoint_plane_axis.as_str(),
        sensor_clipping_v1: sensor_clipping_for_key(sensor_clipping),
        translated_sampling: any_camera_translated(cameras),
    })?;
    Ok(key_with_prefix("vig", VIGNETTING_V3, &payload))
}

pub(crate) fn key_for_ca(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    cameras: &[aurastitch_core::types::CameraPose],
    obs_schema: &aurastitch_core::observations::schema::ObservationsV2,
) -> anyhow::Result<CacheKey> {
    #[derive(serde::Serialize)]
    struct Inputs<'a> {
        ca: &'a str,
        ca_model: &'a str,
        input_assume: &'a str,
        cameras: &'a [aurastitch_core::types::CameraPose],
        // The lens of every camera the solve returned without one.
        lens_groups: &'a [aurastitch_core::lens::LensGroup],
        image_lens_group_ids: &'a [String],
        image_sigs: Vec<(u32, String)>,
    }
    let optimize = project.optimize.clone().unwrap_or_default();
    let image_sigs = image_sig_for_key(project, images)?;
    let payload = stable_json_bytes(&Inputs {
        ca: optimize.ca.as_str(),
        ca_model: optimize.ca_model.as_str(),
        input_assume: project.output.input_assume.as_str(),
        cameras,
        lens_groups: &obs_schema.lens_groups,
        image_lens_group_ids: &obs_schema.image_lens_group_ids,
        image_sigs,
    })?;
    Ok(key_with_prefix("ca", CA_V1, &payload))
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
pub(crate) fn key_for_seam(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    cameras: &[aurastitch_core::types::CameraPose],
    masks: &BTreeMap<u32, MaskImage>,
    exposure: &ExposureResult,
    localwarp_key: Option<&CacheKey>,
    deghost_key: Option<&CacheKey>,
    seam_plugin_sig: &str,
    seam_constraints: Option<&aurastitch_project::SeamConstraintsV1>,
) -> anyhow::Result<CacheKey> {
    // ADR-0032: constraint-free projects must keep their previous seam
    // keys byte-for-byte, so the absent case serializes exactly the historical
    // `Inputs` payload and only the constrained case uses the extended struct.
    #[derive(serde::Serialize)]
    struct Inputs<'a> {
        editor: &'a aurastitch_core::panorama::EditorState,
        photometric: &'a aurastitch_project::PhotometricSettingsV1,
        parallax: &'a aurastitch_core::parallax::ParallaxSettingsV1,
        optimize: Option<&'a aurastitch_project::ProjectOptimizeV1>,
        cameras: &'a [aurastitch_core::types::CameraPose],
        masks: Vec<(u32, String)>,
        exposure: &'a ExposureResult,
        image_sigs: Vec<(u32, String, i32)>,
        localwarp_key: Option<&'a str>,
        deghost_key: Option<&'a str>,
        seam_plugin: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        input_assume: Option<&'a str>,
    }
    #[derive(serde::Serialize)]
    struct ConstrainedInputs<'a> {
        editor: &'a aurastitch_core::panorama::EditorState,
        photometric: &'a aurastitch_project::PhotometricSettingsV1,
        parallax: &'a aurastitch_core::parallax::ParallaxSettingsV1,
        optimize: Option<&'a aurastitch_project::ProjectOptimizeV1>,
        cameras: &'a [aurastitch_core::types::CameraPose],
        masks: Vec<(u32, String)>,
        exposure: &'a ExposureResult,
        image_sigs: Vec<(u32, String, i32)>,
        localwarp_key: Option<&'a str>,
        deghost_key: Option<&'a str>,
        seam_plugin: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        input_assume: Option<&'a str>,
        /// Canvas dims + sidecar content hash of the constraint layer.
        seam_constraints: SeamConstraintKeyV1<'a>,
    }
    #[derive(serde::Serialize)]
    struct SeamConstraintKeyV1<'a> {
        canvas_width: u32,
        canvas_height: u32,
        content_hash: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        image_map: Option<&'a BTreeMap<u32, u32>>,
    }
    let mut mask_hashes = Vec::new();
    for (id, m) in masks {
        mask_hashes.push((*id, aurastitch_project::compute_mask_hash(m)));
    }
    let mut image_sigs: Vec<(u32, String, i32)> = Vec::with_capacity(project.images.len());
    let base = image_sig_for_key(project, images)?;
    let mut by_id: BTreeMap<u32, String> = BTreeMap::new();
    for (id, sig) in base {
        by_id.insert(id, sig);
    }
    for img in &project.images {
        let sig = by_id
            .get(&img.id)
            .cloned()
            .unwrap_or_else(|| img.image.content_hash.clone().unwrap_or_default());
        image_sigs.push((img.id, sig, img.priority));
    }
    // The decode version in the image signatures tells sRGB from linear
    // input, except in EMoR mode, where the samples stay encoded and the
    // seam costs read them through this setting if the fit falls back.
    let input_assume = (Pipeline::response_mode_is_emor(project)
        && project.output.input_assume == "linear")
        .then_some("linear");
    let payload = match seam_constraints {
        None => stable_json_bytes(&Inputs {
            editor: &project.editor,
            photometric: &project.photometric,
            parallax: &project.parallax,
            optimize: project.optimize.as_ref(),
            cameras,
            masks: mask_hashes,
            exposure,
            image_sigs,
            localwarp_key: localwarp_key.map(|k| k.0.as_str()),
            deghost_key: deghost_key.map(|k| k.0.as_str()),
            seam_plugin: seam_plugin_sig,
            input_assume,
        })?,
        Some(sc) => {
            let content_hash = sc.layer.content_hash.as_deref().unwrap_or_default();
            stable_json_bytes(&ConstrainedInputs {
                editor: &project.editor,
                photometric: &project.photometric,
                parallax: &project.parallax,
                optimize: project.optimize.as_ref(),
                cameras,
                masks: mask_hashes,
                exposure,
                image_sigs,
                localwarp_key: localwarp_key.map(|k| k.0.as_str()),
                deghost_key: deghost_key.map(|k| k.0.as_str()),
                seam_plugin: seam_plugin_sig,
                input_assume,
                seam_constraints: SeamConstraintKeyV1 {
                    canvas_width: sc.canvas_width,
                    canvas_height: sc.canvas_height,
                    content_hash,
                    image_map: sc.image_map.as_ref(),
                },
            })?
        }
    };
    Ok(key_with_prefix("seam", SEAM_V2, &payload))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn key_for_flow(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    cameras: &[aurastitch_core::types::CameraPose],
    masks: &BTreeMap<u32, MaskImage>,
    exposure: &ExposureResult,
    i: usize,
    j: usize,
    flow_w: u32,
    flow_h: u32,
) -> anyhow::Result<CacheKey> {
    #[derive(serde::Serialize)]
    struct Inputs<'a> {
        version: &'a str,
        editor: &'a aurastitch_core::panorama::EditorState,
        photometric: &'a aurastitch_project::PhotometricSettingsV1,
        optimize: Option<&'a aurastitch_project::ProjectOptimizeV1>,
        cameras: &'a [aurastitch_core::types::CameraPose],
        masks: Vec<(u32, String)>,
        exposure: &'a ExposureResult,
        images_ij: [(u32, String); 2],
        pair: (usize, usize),
        flow_w: u32,
        flow_h: u32,
    }
    let mut mask_hashes = Vec::new();
    for (id, m) in masks {
        mask_hashes.push((*id, aurastitch_project::compute_mask_hash(m)));
    }
    let base = image_sig_for_key(project, images)?;
    let mut by_id: BTreeMap<u32, String> = BTreeMap::new();
    for (id, sig) in base {
        by_id.insert(id, sig);
    }
    let img_i = project
        .images
        .get(i)
        .map(|img| {
            let sig = by_id
                .get(&img.id)
                .cloned()
                .unwrap_or_else(|| img.image.content_hash.clone().unwrap_or_default());
            (img.id, sig)
        })
        .unwrap_or((i as u32, format!("missing:{i}")));
    let img_j = project
        .images
        .get(j)
        .map(|img| {
            let sig = by_id
                .get(&img.id)
                .cloned()
                .unwrap_or_else(|| img.image.content_hash.clone().unwrap_or_default());
            (img.id, sig)
        })
        .unwrap_or((j as u32, format!("missing:{j}")));
    let images_ij = [img_i, img_j];
    let payload = stable_json_bytes(&Inputs {
        version: FLOW_BLOCK_V1,
        editor: &project.editor,
        photometric: &project.photometric,
        optimize: project.optimize.as_ref(),
        cameras,
        masks: mask_hashes,
        exposure,
        images_ij,
        pair: (i, j),
        flow_w,
        flow_h,
    })?;
    Ok(key_with_prefix("flow", FLOW_BLOCK_V1, &payload))
}

pub(crate) fn key_for_localwarp(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    cameras: &[aurastitch_core::types::CameraPose],
    masks: &BTreeMap<u32, MaskImage>,
    exposure: &ExposureResult,
) -> anyhow::Result<CacheKey> {
    #[derive(serde::Serialize)]
    struct Inputs<'a> {
        version: &'a str,
        editor: &'a aurastitch_core::panorama::EditorState,
        photometric: &'a aurastitch_project::PhotometricSettingsV1,
        optimize: Option<&'a aurastitch_project::ProjectOptimizeV1>,
        cameras: &'a [aurastitch_core::types::CameraPose],
        masks: Vec<(u32, String)>,
        exposure: &'a ExposureResult,
        image_sigs: Vec<(u32, String)>,
    }
    let mut mask_hashes = Vec::new();
    for (id, m) in masks {
        mask_hashes.push((*id, aurastitch_project::compute_mask_hash(m)));
    }
    let image_sigs = image_sig_for_key(project, images)?;
    let payload = stable_json_bytes(&Inputs {
        version: LOCALWARP_MESH_V1,
        editor: &project.editor,
        photometric: &project.photometric,
        optimize: project.optimize.as_ref(),
        cameras,
        masks: mask_hashes,
        exposure,
        image_sigs,
    })?;
    Ok(key_with_prefix("localwarp", LOCALWARP_MESH_V1, &payload))
}

pub(crate) fn key_for_deghost(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    cameras: &[aurastitch_core::types::CameraPose],
    masks: &BTreeMap<u32, MaskImage>,
    exposure: &ExposureResult,
    localwarp_key: Option<&CacheKey>,
) -> anyhow::Result<CacheKey> {
    let passes = capture_passes::for_auto_deghost(project);
    deghost_key_with_passes(
        project,
        images,
        cameras,
        masks,
        exposure,
        localwarp_key,
        passes.as_deref(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn deghost_key_with_passes(
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    cameras: &[aurastitch_core::types::CameraPose],
    masks: &BTreeMap<u32, MaskImage>,
    exposure: &ExposureResult,
    localwarp_key: Option<&CacheKey>,
    capture_passes: Option<&[u16]>,
) -> anyhow::Result<CacheKey> {
    #[derive(serde::Serialize)]
    struct Inputs<'a> {
        version: &'a str,
        input_assume: &'a str,
        editor: &'a aurastitch_core::panorama::EditorState,
        photometric: &'a aurastitch_project::PhotometricSettingsV1,
        optimize: Option<&'a aurastitch_project::ProjectOptimizeV1>,
        cameras: &'a [aurastitch_core::types::CameraPose],
        masks: Vec<(u32, String)>,
        exposure: &'a ExposureResult,
        image_sigs: Vec<(u32, String)>,
        localwarp_key: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        capture_passes: Option<&'a [u16]>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        motion_reference_white_balance: bool,
    }
    let mut mask_hashes = Vec::new();
    for (id, m) in masks {
        mask_hashes.push((*id, aurastitch_project::compute_mask_hash(m)));
    }
    let image_sigs = image_sig_for_key(project, images)?;
    let version = if project.photometric.deghost == "auto"
        && aurastitch_core::deghost::uses_upright_cylinder_motion(&project.editor)
    {
        DEGHOST_ROTATED_CYLINDER
    } else if capture_passes.is_some() {
        if project.editor.projection == aurastitch_core::Projection::Rectilinear {
            DEGHOST_RECTILINEAR_PASSES
        } else {
            DEGHOST_AUTO_PASSES_V1
        }
    } else if project.photometric.deghost == "auto" {
        DEGHOST_AUTO_V1
    } else {
        DEGHOST_V1
    };
    let payload = stable_json_bytes(&Inputs {
        version,
        input_assume: &project.output.input_assume,
        editor: &project.editor,
        photometric: &project.photometric,
        optimize: project.optimize.as_ref(),
        cameras,
        masks: mask_hashes,
        exposure,
        image_sigs,
        localwarp_key: localwarp_key.map(|k| k.0.as_str()),
        capture_passes,
        motion_reference_white_balance: uses_motion_reference_white_balance(project),
    })?;
    Ok(key_with_prefix("deghost", version, &payload))
}

/// A file the preview reads by path, with its [`aurastitch_project::file_stamp`].
#[derive(serde::Serialize)]
pub(crate) struct ExternalFileStamp {
    path: PathBuf,
    /// `(size, mtime)`; `None` when the file cannot be read.
    stat: Option<(u64, u64)>,
}

/// The files outside the source images that [`key_for_preview`] has to
/// follow: external patch layers and the OCIO config. Seam constraints are
/// not among them, because their loader checks the recorded content hash.
pub(crate) fn external_file_stamps(
    project_dir: &Path,
    project: &aurastitch_project::AuraProjectV1,
) -> Vec<ExternalFileStamp> {
    let mut paths: Vec<&Path> = Vec::new();
    for patch in project.patches.iter().filter(|patch| patch.enabled) {
        if let aurastitch_core::patch::PatchSource::ExternalLayer {
            rgb_path,
            alpha_path,
            ..
        } = &patch.source
        {
            paths.push(rgb_path);
            paths.extend(alpha_path.as_deref());
        }
    }
    let color = &project.color_management;
    if color.enabled {
        let config = color.ocio_config.as_deref().map(str::trim);
        paths.extend(config.filter(|c| !c.is_empty()).map(Path::new));
    }
    paths
        .into_iter()
        .map(|path| ExternalFileStamp {
            path: path.to_path_buf(),
            stat: aurastitch_project::file_stamp(&resolve_project_path(project_dir, path)),
        })
        .collect()
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
pub(crate) fn key_for_preview(
    project: &aurastitch_project::AuraProjectV1,
    cameras: &[aurastitch_core::types::CameraPose],
    masks: &BTreeMap<u32, MaskImage>,
    exposure_key: &CacheKey,
    seam_key: Option<&CacheKey>,
    localwarp_key: Option<&CacheKey>,
    vignetting_sig: Option<&str>,
    ca_sig: Option<&str>,
    gpu: bool,
    external_files: &[ExternalFileStamp],
) -> anyhow::Result<CacheKey> {
    #[derive(serde::Serialize)]
    struct Inputs<'a> {
        editor: &'a aurastitch_core::panorama::EditorState,
        photometric: &'a aurastitch_project::PhotometricSettingsV1,
        parallax: &'a aurastitch_core::parallax::ParallaxSettingsV1,
        output: &'a aurastitch_project::OutputSettingsV1,
        optimize: Option<&'a aurastitch_project::ProjectOptimizeV1>,
        cameras: &'a [aurastitch_core::types::CameraPose],
        priorities: Vec<(u32, i32, u32)>,
        masks: Vec<(u32, String)>,
        patches: &'a [aurastitch_core::patch::Patch],
        exposure_key: &'a str,
        seam_key: Option<&'a str>,
        localwarp_key: Option<&'a str>,
        vignetting_sig: Option<&'a str>,
        ca_sig: Option<&'a str>,
        // Color management and preview-mode changes affect view transform /
        // tonemapping of the preview PNG; without them a stale preview is served.
        color_management: &'a aurastitch_project::ColorManagementSettingsV1,
        editor_ui_preview_mode: &'a aurastitch_project::EditorPreviewModeV1,
        // GPU vs CPU renders differ within the documented ≤1-code parity
        // envelope, and desktop (gpu prefer) and CLI (gpu off) share one
        // project cache — key the mode or each is served the other's pixels.
        gpu: bool,
        #[serde(skip_serializing_if = "<[_]>::is_empty")]
        external_files: &'a [ExternalFileStamp],
        // The view transform and the automatic blend read these three. They
        // are left out at their defaults, which keeps those keys as they were.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        disabled_images: Vec<u32>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        stereo: bool,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        seam_constraints: bool,
    }
    let mut mask_hashes = Vec::new();
    for (id, m) in masks {
        mask_hashes.push((*id, aurastitch_project::compute_mask_hash(m)));
    }
    let payload = stable_json_bytes(&Inputs {
        editor: &project.editor,
        photometric: &project.photometric,
        parallax: &project.parallax,
        output: &project.output,
        optimize: project.optimize.as_ref(),
        cameras,
        priorities: project
            .images
            .iter()
            .map(|i| (i.id, i.priority, i.blend_priority))
            .collect(),
        masks: mask_hashes,
        patches: &project.patches,
        exposure_key: exposure_key.0.as_str(),
        seam_key: seam_key.map(|k| k.0.as_str()),
        localwarp_key: localwarp_key.map(|k| k.0.as_str()),
        vignetting_sig,
        ca_sig,
        color_management: &project.color_management,
        editor_ui_preview_mode: &project.editor_ui.post_process.preview_mode,
        gpu,
        external_files,
        disabled_images: project
            .images
            .iter()
            .filter(|image| !image.enabled)
            .map(|image| image.id)
            .collect(),
        stereo: project.stereo.as_ref().is_some_and(|s| s.enabled),
        // Presence only: the pins themselves are in the seam key.
        seam_constraints: project.seam_constraints.is_some(),
    })?;
    Ok(key_with_prefix("preview", RENDER_PREVIEW_V1, &payload))
}

pub(crate) fn key_for_semantic_masks(
    project: &aurastitch_project::AuraProjectV1,
    decoded_images: &[image::DynamicImage],
    semantic_plugin_sig: &str,
) -> anyhow::Result<CacheKey> {
    #[derive(serde::Serialize)]
    struct Inputs<'a> {
        images: Vec<(u32, String, Option<String>)>,
        plugin: &'a str,
        hdr_workflow: aurastitch_core::hdr::HdrWorkflow,
        raw_preprocess: &'a aurastitch_core::raw::RawPreprocessParams,
        input_assume: &'a str,
    }
    let mut image_sigs = Vec::with_capacity(project.images.len());
    for (idx, i) in project.images.iter().enumerate() {
        let embedded_sig = if let Some(p) = i.embedded_lens_profile.as_ref() {
            Some(stable_json_sha256_hex(p)?)
        } else {
            None
        };
        let mut image_sig = if let Some(h) = i.image.content_hash.as_deref() {
            h.to_string()
        } else {
            let img = decoded_images
                .get(idx)
                .ok_or_else(|| anyhow::anyhow!("missing decoded image {idx}"))?;
            format!("pixels:{}", pixel_sig_sha256_hex(img))
        };
        if let Some(version) = image_decode_version(project, idx) {
            image_sig.push('|');
            image_sig.push_str(version);
        }
        if let Some(curve) = response_curve_sig(project, idx)? {
            image_sig.push('|');
            image_sig.push_str(&curve);
        }
        image_sigs.push((i.id, image_sig, embedded_sig));
    }
    let payload = stable_json_bytes(&Inputs {
        images: image_sigs,
        plugin: semantic_plugin_sig,
        hdr_workflow: project.photometric.hdr_workflow,
        raw_preprocess: &project.photometric.raw_preprocess,
        input_assume: project.output.input_assume.as_str(),
    })?;
    Ok(key_with_prefix(
        "semantic_masks",
        SEMANTIC_MASKS_V1,
        &payload,
    ))
}

#[cfg(test)]
mod seam_envelope_tests {
    use super::*;

    fn label_map(width: u32, height: u32, labels: Vec<u16>) -> SeamMap {
        SeamMap::LabelMap {
            width,
            height,
            labels,
        }
    }

    fn labels_of(map: &SeamMap) -> (u32, u32, &[u16]) {
        match map {
            SeamMap::LabelMap {
                width,
                height,
                labels,
            } => (*width, *height, labels),
        }
    }

    #[test]
    fn run_length_envelope_round_trips_and_stays_small() {
        // Blocky labels with u16::MAX holes, runs that reach row ends, and
        // a 1-pixel-wide canvas.
        for (w, h) in [(1u32, 7u32), (37, 1), (64, 48), (301, 17)] {
            let labels: Vec<u16> = (0..w * h)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    if (x * 7 + y * 3) % 29 == 0 {
                        u16::MAX
                    } else {
                        ((x / 9 + y / 5) % 4) as u16
                    }
                })
                .collect();
            let map = label_map(w, h, labels);
            let bytes = encode_seam_map(&map).unwrap();
            assert_eq!(&bytes[..8], SEAM_ENVELOPE_V2);
            let decoded = decode_seam_map(&bytes).unwrap();
            assert_eq!(labels_of(&decoded), labels_of(&map), "{w}x{h}");
        }
        let flat = label_map(4000, 300, vec![3; 4000 * 300]);
        let bytes = encode_seam_map(&flat).unwrap();
        assert_eq!(bytes.len(), 24 + 300 * 6, "one run per row");
    }

    #[test]
    fn version_one_entries_still_decode() {
        let (w, h) = (5u32, 3u32);
        let labels: Vec<u16> = (0..15).map(|i| (i % 4) as u16).collect();
        let mut v1 = SEAM_ENVELOPE_V1.to_vec();
        v1.extend_from_slice(&w.to_le_bytes());
        v1.extend_from_slice(&h.to_le_bytes());
        for l in &labels {
            v1.extend_from_slice(&l.to_le_bytes());
        }
        let decoded = decode_seam_map(&v1).unwrap();
        assert_eq!(labels_of(&decoded), (w, h, labels.as_slice()));
    }

    #[test]
    fn corrupt_run_length_envelopes_are_rejected() {
        let map = label_map(6, 2, vec![1, 1, 2, 2, 2, 0, 0, 0, 0, 0, 0, 0]);
        let good = encode_seam_map(&map).unwrap();
        // Truncated run, inflated run count, a run crossing its row, a
        // zero-length run, too few pixels.
        let mut truncated = good.clone();
        truncated.pop();
        let mut miscounted = good.clone();
        miscounted[16] += 1;
        let mut crossing = good.clone();
        crossing[24] = 7;
        let mut empty = good.clone();
        empty[24] = 0;
        let mut short = good[..good.len() - 6].to_vec();
        let runs = u64::from_le_bytes(short[16..24].try_into().unwrap()) - 1;
        short[16..24].copy_from_slice(&runs.to_le_bytes());
        for (name, bytes) in [
            ("truncated", truncated),
            ("miscounted", miscounted),
            ("crossing", crossing),
            ("empty", empty),
            ("short", short),
        ] {
            assert!(decode_seam_map(&bytes).is_err(), "{name} must not decode");
        }
        assert!(decode_seam_map(&good).is_ok());
    }
}
