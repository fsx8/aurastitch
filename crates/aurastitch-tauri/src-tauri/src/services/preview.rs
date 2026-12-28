//! Preview encoding services shared by the preview, mask, patch, and editor
//! command domains: PNG encoders, the binary frame encoders,
//! the artifact cache, and the standalone preview stitch.

use serde::Serialize;

use crate::paths;
use crate::services::diag::diag_string;
use crate::services::monitor::apply_monitor_preview_compensation;
use crate::services::project::{apply_preview_preset, project_enabled_only};
use crate::AppState;
use crate::PreviewPathState;
use image::ImageEncoder;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Bounded in-process cache for rendered warped thumbnails. Entries are
/// keyed on (source path, thumb size, effective pose — which embeds the lens
/// state), so a lens/pose edit invalidates by changing the key. Insertion-
/// order eviction keeps the map bounded without a time dimension (rendered
/// thumbs are deterministic content, never stale in themselves).
#[derive(Default)]
pub(crate) struct ThumbCache {
    entries: std::collections::HashMap<String, Vec<u8>>,
    order: std::collections::VecDeque<String>,
}

impl ThumbCache {
    const CAPACITY: usize = 256;

    pub(crate) fn get(&mut self, key: &str) -> Option<&Vec<u8>> {
        self.entries.get(key)
    }

    pub(crate) fn insert(&mut self, key: String, frame: Vec<u8>) {
        // Re-inserting an existing key refreshes the entry; drop the stale
        // queue reference so eviction stays first-insert-order and can never
        // evict a key that was just refreshed.
        if self.entries.contains_key(&key) {
            self.order.retain(|k| k != &key);
        } else if self.entries.len() >= Self::CAPACITY {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, frame);
    }
}

pub(crate) struct ArtifactCache {
    project_hash: String,
    artifacts: Arc<aurastitch_pipeline::FinalArtifacts>,
}
#[derive(Debug, Serialize)]
pub(crate) struct StitchPreviewResponse {
    pub(crate) metrics_json: String,
    pub(crate) preview_path: String,
}
/// First 8 bytes of every PNG stream. The binary frame encoders embed
/// PNG payloads, and the unit tests below assert the magic bytes at the
/// documented offsets so a bad encoder cannot ship silently.
#[cfg(test)]
pub(crate) const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
/// Binary frame returned by `load_image_preview` / `load_image_preview_by_id`.
/// Layout is fixed:
/// `[u32 LE original_w][u32 LE original_h][u32 LE preview_w][u32 LE preview_h][PNG bytes]`.
/// The frontend bridge (`appPreviewImage` in `src/runtime/index.ts`) parses
/// this header; the dims must ride along because the masking canvas maps
/// pointer coordinates with the original size and sizes its brush surface with
/// the preview size.
pub(crate) fn encode_image_preview_frame_bytes(
    png: &[u8],
    original_width: u32,
    original_height: u32,
    preview_width: u32,
    preview_height: u32,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + png.len());
    out.extend_from_slice(&original_width.to_le_bytes());
    out.extend_from_slice(&original_height.to_le_bytes());
    out.extend_from_slice(&preview_width.to_le_bytes());
    out.extend_from_slice(&preview_height.to_le_bytes());
    out.extend_from_slice(png);
    out
}
/// Binary envelope frame for preview commands whose sidecar metadata cannot
/// fit a fixed struct (strings/arrays such as warnings or visible source ids).
/// Layout:
/// `[u32 LE meta_json_len][meta JSON bytes]([u32 LE png_len][PNG bytes])...`
/// — one image for single-preview commands, two (base, overlay) for
/// `project_patch_get_mask_preview`. The sidecar JSON is tiny (bytes, not the
/// heavy payload); the PNG pixels no longer cross IPC as base64.
pub(crate) fn encode_preview_frame_bytes<M: serde::Serialize>(
    meta: &M,
    pngs: &[&[u8]],
) -> Result<Vec<u8>, String> {
    let meta_json = serde_json::to_vec(meta).map_err(|e| e.to_string())?;
    let png_bytes: usize = pngs.iter().map(|png| 4 + png.len()).sum();
    let mut out = Vec::with_capacity(4 + meta_json.len() + png_bytes);
    out.extend_from_slice(&(meta_json.len() as u32).to_le_bytes());
    out.extend_from_slice(&meta_json);
    for png in pngs {
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(png);
    }
    Ok(out)
}
pub(crate) fn compute_artifacts_cache_key(
    project_path: &Path,
    project: &aurastitch_project::AuraProjectV1,
) -> String {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();

    // Artifacts do not depend on UI-only state or patch overlays.
    // Lens profile assets and bindings do not affect artifacts directly; only `lens_groups` do.
    // Clearing these keeps cache invalidation minimal when users manage profiles without applying.
    // When the excluded sections are already empty/default (the common case),
    // hash the project directly and skip the full clone + re-serialize.
    // When the excluded sections would not change the serialized bytes (the
    // common case), hash the project directly and skip the full clone.
    // Comparing serialized editor_ui against the serialized default is exact:
    // the key is the hash of the serialized JSON.
    let editor_ui_is_default = {
        let a = serde_json::to_vec(&project.editor_ui).unwrap_or_default();
        let b =
            serde_json::to_vec(&aurastitch_project::EditorUiStateV1::default()).unwrap_or_default();
        a == b
    };
    let excluded_is_empty = project.patches.is_empty()
        && project.lens_profiles.is_empty()
        && project.lens_profile_bindings.is_empty()
        && project.lens_db_decisions.is_empty()
        && editor_ui_is_default;
    if excluded_is_empty {
        if let Ok(json) = serde_json::to_vec(project) {
            hasher.update(&json);
        }
    } else {
        let mut p = project.clone();
        p.editor_ui = aurastitch_project::EditorUiStateV1::default();
        p.patches.clear();
        p.lens_profiles.clear();
        p.lens_profile_bindings.clear();
        p.lens_db_decisions.clear();
        if let Ok(json) = serde_json::to_vec(&p) {
            hasher.update(&json);
        }
    }
    // Include project directory to disambiguate relative paths.
    if let Some(parent) = project_path.parent() {
        hasher.update(parent.to_string_lossy().as_bytes());
    }
    hasher.update(input_file_stamps(project_path, project));
    hex::encode(hasher.finalize())
}

/// Stamps of the files a render of the project reads: images, masks and the
/// seam constraint layer. They change when a file is edited in place, which
/// leaves the project itself as it was.
fn input_file_stamps(project_path: &Path, project: &aurastitch_project::AuraProjectV1) -> Vec<u8> {
    let dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let images = project.images.iter().map(|image| &image.image.path);
    let masks = project.masks.values().map(|mask| &mask.path);
    let pins = project.seam_constraints.iter().map(|sc| &sc.layer.path);
    let stamps: Vec<_> = images
        .chain(masks)
        .chain(pins)
        .map(|path| aurastitch_project::file_stamp(&dir.join(path)))
        .collect();
    serde_json::to_vec(&stamps).unwrap_or_default()
}

/// Which project state solved gains and a seam map belong to. They are apart
/// because turning or cropping the panorama leaves the gains valid.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RenderExtrasKeys {
    pub(crate) gains: String,
    pub(crate) seam: String,
}

pub(crate) fn render_extras_keys(
    project_path: &Path,
    project: &aurastitch_project::AuraProjectV1,
) -> RenderExtrasKeys {
    let digest = |project: &aurastitch_project::AuraProjectV1| {
        use sha2::Digest as _;
        let mut hasher = sha2::Sha256::new();
        hasher.update(serde_json::to_vec(project).unwrap_or_default());
        hasher.update(input_file_stamps(project_path, project));
        hex::encode(hasher.finalize())
    };

    let mut p = project.clone();
    p.app_version = None;
    p.created_at = None;
    p.editor_ui = Default::default();
    p.metadata = Default::default();
    p.patches.clear();
    p.lens_profiles.clear();
    p.lens_profile_bindings.clear();
    p.lens_db_decisions.clear();
    p.output = aurastitch_project::OutputSettingsV1 {
        input_assume: std::mem::take(&mut p.output.input_assume),
        ..Default::default()
    };
    for image in &mut p.images {
        // Saving records hashes; the file stamps already say what is there.
        image.image.content_hash = None;
        image.image.hash_algorithm.clear();
        image.image.hash_mtime = None;
        image.image.hash_size = None;
    }
    let defaults = aurastitch_project::PhotometricSettingsV1::default();
    p.photometric.tonemap = defaults.tonemap;
    let seam = digest(&p);

    p.editor = aurastitch_core::panorama::EditorState {
        projection: p.editor.projection,
        ..Default::default()
    };
    p.parallax = Default::default();
    p.seam_constraints = None;
    for image in &mut p.images {
        image.priority = 0;
        image.blend_priority = 0;
    }
    let photo = &mut p.photometric;
    photo.seam = defaults.seam;
    photo.seam_mode = defaults.seam_mode;
    photo.seam_align = defaults.seam_align;
    photo.seam_level = defaults.seam_level;
    photo.seam_priority_weight = defaults.seam_priority_weight;
    photo.seam_smoothness_weight = defaults.seam_smoothness_weight;
    photo.seam_mincut_band = defaults.seam_mincut_band;
    photo.deghost = defaults.deghost;
    photo.feather_radius = defaults.feather_radius;
    photo.multiband_levels = defaults.multiband_levels;
    photo.vignetting_strength = defaults.vignetting_strength;
    RenderExtrasKeys {
        gains: digest(&p),
        seam,
    }
}

/// The ids of the included photos, in the order a render numbers them.
pub(crate) fn included_image_ids(project: &aurastitch_project::AuraProjectV1) -> Vec<u32> {
    let included = project.images.iter().filter(|img| img.enabled);
    included.map(|img| img.id).collect()
}

/// A seam map's labels as image ids; labels that name no photo stay.
fn labels_by_id(labels: &[u16], image_ids: &[u32]) -> Vec<u16> {
    labels
        .iter()
        .map(|&label| {
            let id = image_ids.get(usize::from(label)).copied();
            id.and_then(|id| u16::try_from(id).ok()).unwrap_or(label)
        })
        .collect()
}

/// Where the session project lives, or would live before its first save.
pub(crate) fn session_project_path(session: &crate::SessionState) -> PathBuf {
    session.project_path.clone().unwrap_or_else(|| {
        paths::config_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("unsaved.project.json")
    })
}
/// The folder the session project's relative paths start from. Before the first
/// save that is the app's config folder, never the working directory, which is
/// read-only for an app started from the Finder.
pub(crate) fn session_project_dir(session: &crate::SessionState) -> PathBuf {
    let mut path = session_project_path(session);
    path.pop();
    path
}

pub(crate) fn get_cached_artifacts(
    pipeline: &Mutex<aurastitch_pipeline::Pipeline>,
    artifact_cache: &Mutex<Option<ArtifactCache>>,
    project_path: &Path,
    project: &aurastitch_project::AuraProjectV1,
) -> Result<Arc<aurastitch_pipeline::FinalArtifacts>, String> {
    let project_hash = compute_artifacts_cache_key(project_path, project);

    if let Ok(guard) = artifact_cache.lock() {
        if let Some(cache) = guard.as_ref() {
            if cache.project_hash == project_hash {
                return Ok(cache.artifacts.clone());
            }
        }
    }

    // Cache miss or stale. A miss runs the full final-artifacts compute,
    // so UI-path callers must not park behind a job-held pipeline mutex —
    // `try_lock` reports the busy error instead (identical behavior when no
    // job runs, because `try_lock` succeeds immediately in that case).
    let mut pipeline = pipeline
        .try_lock()
        .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
    let artifacts = pipeline
        .compute_final_artifacts(
            project_path,
            project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
        )
        .map_err(|e| diag_string("compute_final_artifacts", e))?;

    let arc_artifacts = Arc::new(artifacts);

    if let Ok(mut guard) = artifact_cache.lock() {
        *guard = Some(ArtifactCache {
            project_hash,
            artifacts: arc_artifacts.clone(),
        });
    }

    Ok(arc_artifacts)
}
/// Test-only: production split stitch_preview into the snapshot + blocking
/// halves; this whole-adapter entry remains so the preview suite can drive
/// the old all-in-one path directly.
#[cfg(test)]
pub(crate) fn stitch_preview_inner(
    state: &AppState,
    inputs: &[PathBuf],
    preview_max_dimension: Option<u32>,
    control_points_json: Option<String>,
    allow_fisheye: bool,
) -> Result<StitchPreviewResponse, String> {
    let params = build_stitch_preview_params(
        state,
        preview_max_dimension,
        control_points_json,
        allow_fisheye,
    )?;
    run_stitch_preview_blocking(state.legacy.clone(), inputs.to_vec(), params)
}

/// Session-dependent half of `stitch_preview_inner`: validates the control
/// points and builds the `StitchParams` from the current session project.
/// Cheap (no decode/compute); the heavy `stitch_images_mock_only` + encode + persist
/// half lives in `run_stitch_preview_blocking` so IPC commands can run it on
/// `spawn_blocking`.
pub(crate) fn build_stitch_preview_params(
    state: &AppState,
    preview_max_dimension: Option<u32>,
    control_points_json: Option<String>,
    allow_fisheye: bool,
) -> Result<aurastitch_core::StitchParams, String> {
    let preview_max_dimension = preview_max_dimension.filter(|v| *v > 0);

    let control_points = match control_points_json {
        Some(s) if !s.trim().is_empty() => {
            let cps: aurastitch_core::control_points::ControlPoints = serde_json::from_str(&s)
                .map_err(|e| format!("invalid control_points_json: {e}"))?;
            Some(cps)
        }
        _ => None,
    };

    let session = state.session.lock().map_err(|_| "session lock poisoned")?;
    let photo = &session.project.photometric;

    let params = aurastitch_core::StitchParams {
        // Inert on this path: `stitch_images_mock_only` is the mock backend
        // (`stitcher_mock`), which places images side by side and never reads
        // `feature_detector`. The value must NOT be copied into a real
        // alignment path — since ADR-0034 `Akaze` is the deterministic grid
        // fixture there; real detection pins `OrbRust` (see
        // `services/project.rs::alignment_cfg_from_project`).
        feature_detector: aurastitch_core::FeatureDetector::Akaze,
        confidence_threshold: 0.8,
        projection: aurastitch_core::Projection::Spherical,
        blend_strength: 5.0,
        force: true,
        allow_fisheye,
        fisheye_output_fov_deg: None, // Use default 90 degrees
        preview_max_dimension: preview_max_dimension.or(Some(2048)),
        control_points,
        exposure_comp: aurastitch_core::photometric::exposure::ExposureCompParams {
            strength: match photo.exposure_comp.as_str() {
                "off" => aurastitch_core::photometric::exposure::ExposureCompStrength::Off,
                "strong" => aurastitch_core::photometric::exposure::ExposureCompStrength::Strong,
                _ => aurastitch_core::photometric::exposure::ExposureCompStrength::On,
            },
            mode: match photo.exposure_mode.as_str() {
                "rgb" => aurastitch_core::photometric::exposure::ExposureMode::Rgb,
                _ => aurastitch_core::photometric::exposure::ExposureMode::Scalar,
            },
            reference_image_idx: photo.exposure_reference_id,
            saturation_threshold: photo.saturation_threshold,
            per_image_gains: {
                let mut m = BTreeMap::new();
                for img in &session.project.images {
                    if let Some(gain) = img.exposure_gain_rgb {
                        m.insert(
                            img.id,
                            aurastitch_core::photometric::exposure::ImageGain {
                                gain_rgb: gain,
                                enabled: true,
                                group_id: img.exposure_group_id.clone(),
                            },
                        );
                    }
                }
                m
            },
        },
        white_balance: aurastitch_core::photometric::white_balance::WhiteBalanceParams {
            kelvin: photo.wb_kelvin,
            tint: photo.wb_tint,
        },
        per_image_white_balance: {
            let mut m = BTreeMap::new();
            for img in &session.project.images {
                m.insert(
                    img.id,
                    aurastitch_core::photometric::white_balance::PerImageWhiteBalance {
                        kelvin_offset: img.wb_kelvin_offset,
                        tint_offset: img.wb_tint_offset,
                    },
                );
            }
            m
        },
        vignetting: Some(aurastitch_core::photometric::vignetting::VignettingParams {
            enabled: true,
            strength: photo.vignetting_strength,
            ..Default::default()
        }),
        exposure_group_ids: {
            let mut m = BTreeMap::new();
            for img in &session.project.images {
                if let Some(gid) = &img.exposure_group_id {
                    m.insert(img.id, gid.clone());
                }
            }
            m
        },
        white_balance_group_ids: {
            let mut m = BTreeMap::new();
            for img in &session.project.images {
                if let Some(gid) = &img.wb_group_id {
                    m.insert(img.id, gid.clone());
                }
            }
            m
        },
        vignette_group_ids: Default::default(),
        hdr_workflow: photo.hdr_workflow,
        tonemap: photo.tonemap.sanitized(),
        raw_preprocess: photo.raw_preprocess.clone(),
        viewpoint_plane_axis: session
            .project
            .optimize
            .as_ref()
            .map(|o| o.viewpoint_plane_axis.clone())
            .unwrap_or_else(|| "z".to_string()),
    };
    drop(session);
    Ok(params)
}

/// Heavy half of the standalone stitch preview: full `stitch_images_mock_only` run +
/// PNG encode + temp-file persist. Runs on a blocking thread; `legacy`
/// is the Arc'd shared preview-path state so the closure stays `'static`.
pub(crate) fn run_stitch_preview_blocking(
    legacy: Arc<PreviewPathState>,
    inputs: Vec<PathBuf>,
    params: aurastitch_core::StitchParams,
) -> Result<StitchPreviewResponse, String> {
    let result =
        aurastitch_core::stitch_images_mock_only(&inputs, params).map_err(|e| e.to_string())?;

    let png = encode_png(&result.preview_image)?;

    let preview_path = persist_preview_png(&legacy, &png)?;

    // The preview pixels are no longer inlined as base64 in
    // this JSON envelope. `persist_preview_png` keeps the canonical copy in
    // the OS temp dir, which is inside the static asset-protocol scope
    // (`$TEMP/**` in tauri.conf.json), so consumers load pixels from
    // `preview_path` (convertFileSrc) instead of a duplicated payload.
    Ok(StitchPreviewResponse {
        metrics_json: serde_json::to_string_pretty(&result.metrics).map_err(|e| e.to_string())?,
        preview_path: preview_path.display().to_string(),
    })
}
pub(crate) fn encode_png(img: &image::DynamicImage) -> Result<Vec<u8>, String> {
    let rgba = img.to_rgba8();
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder
        .write_image(
            &rgba,
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e: image::ImageError| e.to_string())?;
    Ok(png)
}
pub(crate) fn persist_preview_png(state: &PreviewPathState, png: &[u8]) -> Result<PathBuf, String> {
    let mut tmp = tempfile::Builder::new()
        .prefix("aurastitch-preview-")
        .suffix(".png")
        .tempfile()
        .map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut tmp, png).map_err(|e| e.to_string())?;
    let (_file, path) = tmp.keep().map_err(|e| e.to_string())?;

    if let Ok(mut guard) = state.last_preview_path.lock() {
        if let Some(old) = guard.replace(path.clone()) {
            let _ = std::fs::remove_file(old);
        }
    }

    Ok(path)
}
/// Encode a mask overlay as raw PNG bytes. Callers wrap the
/// result in the preview frame envelope or return it directly.
pub(crate) fn mask_overlay_png(
    mask: &aurastitch_core::render::MaskImage,
    opacity: f64,
) -> Result<Vec<u8>, String> {
    let rgba = mask.overlay_rgba(opacity);
    let mut png_bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
    encoder
        .write_image(
            &rgba,
            mask.width,
            mask.height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
    Ok(png_bytes)
}

/// Seam-constraint overlay PNG (ADR-0032): the authored base-canvas
/// raster as a transparent RGBA image with one tinted pixel per pin (the
/// same deterministic per-label palette the engine-frame overlay uses).
pub(crate) fn seam_constraint_overlay_png(
    raster: &aurastitch_project::SeamConstraintRasterV1,
    opacity: f64,
) -> Result<Vec<u8>, String> {
    let alpha = (opacity.clamp(0.0, 1.0) * 180.0) as u8;
    let mut rgba = Vec::with_capacity(raster.pins.len() * 4);
    for v in &raster.pins {
        if *v == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
            continue;
        }
        let c = aurastitch_core::seam::utils::constraint_pin_color(*v as usize - 1);
        rgba.extend_from_slice(&[c.0[0], c.0[1], c.0[2], alpha]);
    }
    let mut png_bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
    encoder
        .write_image(
            &rgba,
            raster.canvas_width,
            raster.canvas_height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
    Ok(png_bytes)
}

/// Test helper shared by command/service test modules: write a solid-color
/// PNG at the given size.
#[cfg(test)]
pub(crate) fn write_png(path: &Path, w: u32, h: u32, rgba: [u8; 4]) {
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba(rgba));
    image::DynamicImage::ImageRgba8(img).save(path).unwrap();
}
pub(crate) async fn editor_render_preview_inner(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    max_dimension: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    // Cheap session/settings snapshot on the async worker; the heavy render +
    // overlay + encode core runs on spawn_blocking. Shared-state handles
    // are cloned Arcs so the closure stays 'static.
    let (
        project_path,
        mut project,
        image_ids,
        extras_keys,
        prefs,
        cache_dir,
        gpu_enabled,
        gpu_device_id,
    ) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;

        let proj_path = session_project_path(&session);
        let extras_keys = render_extras_keys(&proj_path, &session.project);
        let cache_dir = settings
            .preferences
            .cache_dir
            .clone()
            .or_else(|| paths::default_cache_dir().ok())
            .unwrap_or_else(|| PathBuf::from(".aurastitch-cache"));
        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
        (
            proj_path,
            project_enabled_only(&project_with_preview_mode(
                session.project.clone(),
                session.editor_preview_mode,
            )),
            included_image_ids(&session.project),
            extras_keys,
            settings.preferences.clone(),
            cache_dir,
            gpu_enabled,
            gpu_device_id,
        )
    };

    if let Some(max_dim) = max_dimension.filter(|v| *v > 0) {
        // Best-effort downscale the editor output (and crop) for faster UI updates.
        let (cur_out_w, cur_out_h) = project.editor.output_size();
        let cur_out_w = cur_out_w.max(1);
        let cur_out_h = cur_out_h.max(1);
        let scale = (max_dim as f64) / (cur_out_w.max(cur_out_h) as f64);
        if scale < 1.0 {
            let new_out_w = ((cur_out_w as f64) * scale).round().max(1.0) as u32;
            let new_out_h = ((cur_out_h as f64) * scale).round().max(1.0) as u32;
            let sx = (new_out_w as f64) / (cur_out_w as f64);
            let sy = (new_out_h as f64) / (cur_out_h as f64);
            let base_w = project.editor.output_width.max(1);
            let base_h = project.editor.output_height.max(1);
            project.editor.output_width = ((base_w as f64) * sx).round().max(1.0) as u32;
            project.editor.output_height = ((base_h as f64) * sy).round().max(1.0) as u32;
            if let Some(r) = project.editor.crop_rect {
                project.editor.crop_rect = aurastitch_core::panorama::scale_crop_rect(
                    r,
                    base_w,
                    base_h,
                    project.editor.output_width,
                    project.editor.output_height,
                );
            }
        }
    } else {
        apply_preview_preset(&mut project, &prefs.preview_preset);
    }

    let mut cm_warnings: Vec<String> = Vec::new();
    if project.color_management.enabled {
        if aurastitch_core::color::ViewTransform::from_ocio_display_view(
            &project.color_management.display,
            &project.color_management.view,
        )
        .is_none()
        {
            cm_warnings.push(format!(
                "Unsupported display/view: {} / {} (falling back to unmanaged).",
                project.color_management.display, project.color_management.view
            ));
        }

        if let Some(cfg) = project
            .color_management
            .ocio_config
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            let p = PathBuf::from(cfg);
            let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
            let abs = if p.is_absolute() {
                p
            } else {
                project_dir.join(p)
            };
            if !abs.is_file() {
                cm_warnings.push(format!(
                    "OCIO config not found: {} (falling back to unmanaged).",
                    abs.display()
                ));
            } else if let Ok(info) = aurastitch_core::color::load_ocio_config_info(&abs) {
                if !info.displays.is_empty() {
                    if !info
                        .displays
                        .contains_key(project.color_management.display.as_str())
                    {
                        cm_warnings.push(format!(
                            "OCIO display '{}' not found in config {}.",
                            project.color_management.display,
                            abs.display()
                        ));
                    } else if let Some(views) =
                        info.displays.get(project.color_management.display.as_str())
                    {
                        if !views.iter().any(|v| v == &project.color_management.view) {
                            cm_warnings.push(format!(
                                "OCIO view '{}' not found for display '{}' in config {}.",
                                project.color_management.view,
                                project.color_management.display,
                                abs.display()
                            ));
                        }
                    }
                }
            }
        }
    }

    // The render + overlay-composite + PNG-encode core is long CPU/IO
    // work and acquires the shared pipeline mutex, so it runs on
    // spawn_blocking with the try_lock busy policy — a UI-path preview must
    // never park a Tokio worker behind a job-held lock (nor the main thread,
    // which this async command already left).
    let pipeline = state.pipeline.clone();
    let gpu_diagnostics = state.gpu_diagnostics.clone();
    let render_extras = state.render_extras.clone();
    let window_blocking = window.clone();
    tauri::async_runtime::spawn_blocking(move || {
        editor_render_preview_blocking(
            window_blocking,
            pipeline,
            gpu_diagnostics,
            render_extras,
            extras_keys,
            image_ids,
            project_path,
            project,
            prefs,
            cache_dir,
            gpu_enabled,
            gpu_device_id,
            cm_warnings,
        )
    })
    .await
    .map_err(|e| format!("preview render task failed: {e}"))?
}

/// Heavy core of the editor preview render: pipeline acquire +
/// `stitch_preview`, render-extras publish, seam/mask/exposure/ghost/cost
/// overlay compositing, monitor-preview compensation, and PNG encode. Runs on
/// a blocking thread; acquires the pipeline with the UI-path try_lock policy.
#[allow(clippy::too_many_arguments)]
fn editor_render_preview_blocking(
    window: tauri::Window,
    pipeline: Arc<Mutex<aurastitch_pipeline::Pipeline>>,
    gpu_diagnostics: crate::services::pipeline::GpuDiagnosticsSlot,
    render_extras: Arc<Mutex<Option<crate::RenderExtrasSnapshot>>>,
    extras_keys: RenderExtrasKeys,
    image_ids: Vec<u32>,
    project_path: PathBuf,
    project: aurastitch_project::AuraProjectV1,
    prefs: crate::settings::PreferencesV1,
    cache_dir: PathBuf,
    gpu_enabled: bool,
    gpu_device_id: Option<String>,
    cm_warnings: Vec<String>,
) -> Result<tauri::ipc::Response, String> {
    let res = {
        let mut guard = pipeline
            .try_lock()
            .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
        if guard.cache_dir() != cache_dir.as_path() {
            *guard = aurastitch_pipeline::Pipeline::new(cache_dir.clone());
        }
        guard.set_gpu_enabled(gpu_enabled);
        guard.set_gpu_device_id(gpu_device_id);
        let res = guard
            .stitch_preview(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .map_err(|e| diag_string("editor_render_preview", e))?;
        crate::services::pipeline::record_gpu_render_diagnostics(&gpu_diagnostics, &res.run_report);
        res
    };

    // Read exposure: publish the solved per-image gains and the
    // SeamMap label map from this run for the live PE renderer. Read-only
    // snapshot; failure to publish never fails the preview. The render knows
    // the included photos by position; the session knows them by id.
    {
        let gains = image_ids
            .iter()
            .zip(&res.exposure.gains)
            .map(|(id, gain)| (id.to_string(), gain.gain_rgb.map(f64::from)))
            .collect();
        let seam = res.seam.as_ref().map(|seam| match seam {
            aurastitch_core::seam::SeamMap::LabelMap {
                width,
                height,
                labels,
            } => crate::SeamLabelMapSnapshot {
                width: *width,
                height: *height,
                labels: labels_by_id(labels, &image_ids),
            },
        });
        if let Ok(mut extras) = render_extras.lock() {
            *extras = Some(crate::RenderExtrasSnapshot {
                gains,
                seam,
                keys: extras_keys,
            });
        }
    };

    let mut preview_img = image::load_from_memory(&res.preview_png).map_err(|e| e.to_string())?;

    if project.editor_ui.overlays.seam_overlay_enabled {
        // ADR-0032: the constraint tint composites UNDER the seam view
        // so an ownership stroke reads against the seam it pins. Best-effort:
        // an unreadable constraint layer never fails the settle frame.
        if project.seam_constraints.is_some() {
            let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
            let (out_w, out_h) = project.editor.output_size();
            if let Ok(Some(field)) =
                aurastitch_project::load_seam_constraints_field(project_dir, &project, out_w, out_h)
            {
                aurastitch_core::seam::utils::draw_constraint_overlay(
                    &mut preview_img,
                    &field.pins,
                    field.width,
                    field.height,
                );
            }
        }
        if let Some(seam) = &res.seam {
            let mode = match project.editor_ui.overlays.seam_overlay_mode.as_str() {
                "regions" => aurastitch_core::seam::utils::SeamOverlayMode::Regions,
                _ => aurastitch_core::seam::utils::SeamOverlayMode::Lines,
            };
            aurastitch_core::seam::utils::draw_seam_overlay(&mut preview_img, seam, mode);
        }
    }

    let mut rgba = preview_img.to_rgba8();

    if project.editor_ui.overlays.mask_overlay_enabled {
        if let Some(seam) = &res.seam {
            use std::collections::BTreeMap;

            let plane_axis = project
                .optimize
                .as_ref()
                .map(|o| o.viewpoint_plane_axis.as_str())
                .unwrap_or("z");

            let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
            let mut masks = BTreeMap::new();
            for img in &project.images {
                let image_id = img.id;
                let mask = if let Some(m_ref) = project.masks.get(&image_id) {
                    let p = project_dir.join(&m_ref.path);
                    match aurastitch_core::input_guard::open_image(&p) {
                        Ok(im) => aurastitch_core::render::MaskImage::from_image_rgb(&im),
                        Err(_) => {
                            // Best-effort: missing/bad mask file -> treat as empty.
                            let (w, h) =
                                aurastitch_core::input::load_image_dimensions(&img.image.path)
                                    .unwrap_or((rgba.width(), rgba.height()));
                            aurastitch_core::render::MaskImage::new_empty(w, h)
                        }
                    }
                } else {
                    let (w, h) = aurastitch_core::input::load_image_dimensions(&img.image.path)
                        .unwrap_or((rgba.width(), rgba.height()));
                    aurastitch_core::render::MaskImage::new_empty(w, h)
                };
                masks.insert(image_id, mask);
            }

            let ov = aurastitch_core::render::diagnostic_overlays::mask_overlay_from_seam_rgba8(
                seam,
                &masks,
                &res.cameras,
                &project.editor,
                plane_axis,
                0.60,
            );
            if ov.len() == (rgba.width() as usize) * (rgba.height() as usize) * 4 {
                aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(
                    rgba.as_mut(),
                    &ov,
                );
            }
        }
    }

    if project.editor_ui.overlays.exposure_overlay_enabled {
        if let Some(seam) = &res.seam {
            let mode = project
                .editor_ui
                .overlays
                .exposure_overlay_mode
                .trim()
                .to_ascii_lowercase();
            let ov = match mode.as_str() {
                "rgb" | "gain_rgb" => {
                    aurastitch_core::render::diagnostic_overlays::exposure_gain_rgb_overlay_rgba8(
                        seam,
                        &res.exposure,
                        2.0,
                    )
                }
                _ => aurastitch_core::render::diagnostic_overlays::exposure_ev_overlay_rgba8(
                    seam,
                    &res.exposure,
                    2.0,
                ),
            };
            aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(
                rgba.as_mut(),
                &ov,
            );
        }
    }
    if project.editor_ui.overlays.ghost_overlay_enabled {
        if let Some(bias) = &res.deghost {
            let ov = aurastitch_core::render::diagnostic_overlays::ghost_prob_overlay_rgba8(bias);
            if ov.len() == (rgba.width() as usize) * (rgba.height() as usize) * 4 {
                aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(
                    rgba.as_mut(),
                    &ov,
                );
            }
        }
    }
    if project.editor_ui.overlays.cost_overlay_enabled {
        let ov = aurastitch_core::render::diagnostic_overlays::sobel_cost_overlay_rgba8(&rgba);
        aurastitch_core::render::diagnostic_overlays::alpha_blend_rgba8_inplace(rgba.as_mut(), &ov);
    }

    let mut warnings: Vec<String> = cm_warnings;
    apply_monitor_preview_compensation(&window, &prefs, &mut rgba, &mut warnings);

    // Best-effort clipping heuristic based on the final 8-bit preview.
    // This is intentionally non-blocking and bounded.
    let total = (rgba.width() as u64)
        .saturating_mul(rgba.height() as u64)
        .max(1);
    let mut sat = 0u64;
    for p in rgba.pixels() {
        if p[3] == 0 {
            continue;
        }
        if p[0] == 255 || p[1] == 255 || p[2] == 255 {
            sat += 1;
        }
    }
    let sat_frac = (sat as f64) / (total as f64);
    if sat_frac >= 0.01 {
        warnings.push(format!(
            "Likely highlight clipping: {:.1}% of pixels are saturated (>=255).",
            sat_frac * 100.0
        ));
    }

    let png_bytes = encode_png(&image::DynamicImage::ImageRgba8(rgba))?;

    warnings.sort();
    warnings.dedup();
    let (out_w, out_h) = project.editor.output_size();
    // Binary IPC envelope: tiny sidecar JSON + the raw PNG payload.
    Ok(tauri::ipc::Response::new(encode_preview_frame_bytes(
        &serde_json::json!({
            "width": out_w,
            "height": out_h,
            "warnings": warnings,
        }),
        &[&png_bytes],
    )?))
}
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) async fn detail_view_render_inner(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    u: f64,
    v: f64,
    patch_w: u32,
    patch_h: u32,
    mode: String,
    zoom: f32,
    preferred_source_id: Option<u32>,
    stitched: Option<bool>,
) -> Result<tauri::ipc::Response, String> {
    let mode = match mode.trim().to_ascii_lowercase().as_str() {
        "zoom" => aurastitch_project::DetailViewerModeV1::Zoom,
        "perspective" => aurastitch_project::DetailViewerModeV1::Perspective,
        other => return Err(format!("unknown mode: {other}")),
    };

    // The detail render acquires the shared pipeline mutex and decodes
    // source images, so it runs on spawn_blocking with the UI-path try_lock
    // policy (never parks a Tokio worker behind a job-held lock).
    let pipeline = state.pipeline.clone();
    let settings = state.settings.clone();
    let session = state.session.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        detail_view_render_blocking(
            pipeline,
            settings,
            session,
            u,
            v,
            patch_w,
            patch_h,
            mode,
            zoom,
            preferred_source_id,
            stitched.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| format!("detail view render task failed: {e}"))??;

    let prefs = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?
        .preferences
        .clone();
    let mut rgba = image::load_from_memory(&res.png)
        .map_err(|e| format!("failed to decode detail preview PNG: {e}"))?
        .to_rgba8();
    let mut warnings = Vec::new();
    apply_monitor_preview_compensation(&window, &prefs, &mut rgba, &mut warnings);

    let png_bytes =
        encode_png(&image::DynamicImage::ImageRgba8(rgba)).map_err(|e| e.to_string())?;
    // Binary IPC envelope: tiny sidecar JSON + the raw PNG payload.
    Ok(tauri::ipc::Response::new(encode_preview_frame_bytes(
        &serde_json::json!({
            "width": res.width,
            "height": res.height,
            "visible_source_ids": res.visible_source_ids,
            "selected_source_id": res.selected_source_id,
        }),
        &[&png_bytes],
    )?))
}

/// Apply the session's editor preview mode to a project clone before render.
pub(crate) fn project_with_preview_mode(
    mut project: aurastitch_project::AuraProjectV1,
    preview_mode: aurastitch_project::EditorPreviewModeV1,
) -> aurastitch_project::AuraProjectV1 {
    project.editor_ui.post_process.preview_mode = preview_mode;
    project
}

/// Rendered detail-view patch: the pipeline's PNG bytes plus the metadata
/// the live preview's IPC envelope carries. Shared by `detail_view_render`
/// (monitor-compensated screen output) and `detail_view_save_snapshot`
/// (native-resolution file output, no monitor compensation — the snapshot is
/// the render, not what this particular display does to it).
#[derive(Debug)]
pub(crate) struct DetailViewRenderPng {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) png: Vec<u8>,
    pub(crate) visible_source_ids: Vec<u32>,
    pub(crate) selected_source_id: Option<u32>,
}

/// The detail-view render core (project load + pipeline call) shared by the
/// live `detail_view_render` IPC and the snapshot save — one code path so the
/// on-screen patch and the saved snapshot always match. Runs on a
/// blocking thread with Arc'd shared-state handles; acquires the pipeline
/// with the UI-path try_lock policy (busy error, never parks behind a
/// job-held lock).
#[allow(clippy::too_many_arguments)]
pub(crate) fn detail_view_render_blocking(
    pipeline: Arc<Mutex<aurastitch_pipeline::Pipeline>>,
    settings: Arc<Mutex<crate::settings::UserSettingsV1>>,
    session: Arc<Mutex<crate::SessionState>>,
    u: f64,
    v: f64,
    patch_w: u32,
    patch_h: u32,
    mode: aurastitch_project::DetailViewerModeV1,
    zoom: f32,
    preferred_source_id: Option<u32>,
    stitched: bool,
) -> Result<DetailViewRenderPng, String> {
    let (project_path, project, cache_dir, gpu_enabled, gpu_device_id) = {
        let settings = settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let session = session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;

        let proj_path = session.project_path.clone().unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });
        let cache_dir = settings
            .preferences
            .cache_dir
            .clone()
            .or_else(|| paths::default_cache_dir().ok())
            .unwrap_or_else(|| PathBuf::from(".aurastitch-cache"));
        let (gpu_enabled, gpu_device_id) = settings.preferences.resolved_gpu_runtime();
        (
            proj_path,
            project_enabled_only(&project_with_preview_mode(
                session.project.clone(),
                session.editor_preview_mode,
            )),
            cache_dir,
            gpu_enabled,
            gpu_device_id,
        )
    };

    let res = {
        let mut guard = pipeline
            .try_lock()
            .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
        if guard.cache_dir() != cache_dir.as_path() {
            *guard = aurastitch_pipeline::Pipeline::new(cache_dir.clone());
        }
        guard.set_gpu_enabled(gpu_enabled);
        guard.set_gpu_device_id(gpu_device_id);
        if stitched {
            guard
                .render_detail_view_stitched_png(
                    &project_path,
                    &project,
                    aurastitch_core::ba_backend::BaBackend::InProcess,
                    u,
                    v,
                    mode,
                    zoom,
                    patch_w,
                    patch_h,
                )
                .map_err(|e| diag_string("detail_view_render", e))?
        } else {
            guard
                .render_detail_view_single_source_png(
                    &project_path,
                    &project,
                    aurastitch_core::ba_backend::BaBackend::InProcess,
                    u,
                    v,
                    mode,
                    zoom,
                    patch_w,
                    patch_h,
                    preferred_source_id,
                )
                .map_err(|e| diag_string("detail_view_render", e))?
        }
    };

    Ok(DetailViewRenderPng {
        width: res.width,
        height: res.height,
        png: res.png,
        visible_source_ids: res.visible_source_ids,
        selected_source_id: res.selected_source_id,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn thumb_cache_evicts_oldest_beyond_capacity() {
        let mut cache = super::ThumbCache::default();
        for i in 0..300 {
            cache.insert(format!("k{i}"), vec![i as u8]);
        }
        // Capacity-bounded: the oldest keys are gone, the newest remain.
        assert!(cache.get("k0").is_none());
        assert!(cache.get("k299").is_some());
        // Re-inserting refreshes nothing about order here, but a present
        // key always reads back its value.
        cache.insert("fresh".to_string(), vec![9]);
        assert_eq!(cache.get("fresh").map(|v| v[0]), Some(9));
    }

    use super::*;
    use crate::services::session::blank_project;
    use image::GenericImageView as _;

    #[test]
    fn compute_artifacts_cache_key_ignores_ui_only_sections() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("p.json");
        let mut p = blank_project();
        p.images.push(aurastitch_project::ProjectImageV1 {
            id: 0,
            image: aurastitch_project::ImageRef {
                path: PathBuf::from("/tmp/x.png"),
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
        });
        let base_key = compute_artifacts_cache_key(&project_path, &p);
        // UI-only churn must not change the key.
        p.editor_ui.editor_backup_panorama =
            Some(aurastitch_core::panorama::EditorState::default());
        let after_ui = compute_artifacts_cache_key(&project_path, &p);
        assert_eq!(base_key, after_ui, "editor_ui must not affect the key");
        // Semantic edits must change the key.
        p.editor.global_yaw_deg += 1.0;
        let after_edit = compute_artifacts_cache_key(&project_path, &p);
        assert_ne!(base_key, after_edit);

        // So must an edit of a source image or a mask in place.
        let (image, mask) = (dir.path().join("x.png"), dir.path().join("mask.png"));
        std::fs::write(&image, b"one").unwrap();
        std::fs::write(&mask, b"one").unwrap();
        p.images[0].image.path = image.clone();
        p.masks.insert(
            0,
            serde_json::from_value(serde_json::json!({ "path": "mask.png" })).unwrap(),
        );
        let mut before = compute_artifacts_cache_key(&project_path, &p);
        assert_eq!(before, compute_artifacts_cache_key(&project_path, &p));
        for file in [image, mask] {
            std::fs::write(&file, b"longer").unwrap();
            let after = compute_artifacts_cache_key(&project_path, &p);
            assert_ne!(before, after, "{}", file.display());
            before = after;
        }
    }
    use crate::commands::batch::BatchQueueRegistry;
    use crate::jobs;
    use crate::services::launch::{LaunchContext, OpenTargetKind};
    use crate::settings;
    use crate::undo;
    use crate::{AppState, PreviewPathState, SessionState};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    #[test]
    fn stitch_preview_returns_png_and_persists_preview_path() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("cache");
        let settings = settings::UserSettingsV1::default();
        let pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
        let state = AppState {
            legacy: Arc::new(PreviewPathState::default()),
            thumb_cache: std::sync::Mutex::new(ThumbCache::default()),
            settings: Arc::new(Mutex::new(settings)),
            session: Arc::new(Mutex::new(SessionState {
                project_path: None,
                project: blank_project(),
                editor_preview_mode: aurastitch_project::EditorPreviewModeV1::DisplayReferred,
                dirty: false,
                undo: undo::UndoStack::default(),
                last_autosave_at: None,
                last_autosave_bytes: None,
            })),
            launch_context: LaunchContext {
                kind: OpenTargetKind::None,
                path: None,
                message: None,
                restored_session: false,
            },
            jobs: jobs::JobManager::default(),
            pipeline: Arc::new(Mutex::new(pipeline)),
            batch_queues: Arc::new(Mutex::new(BatchQueueRegistry::default())),
            artifact_cache: Arc::new(Mutex::new(None)),
            render_extras: Arc::new(Mutex::new(None)),
            gpu_diagnostics: crate::services::pipeline::new_gpu_diagnostics_slot(),
        };
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");
        write_png(&a, 64, 32, [255, 0, 0, 255]);
        write_png(&b, 64, 32, [0, 255, 0, 255]);
        let res = stitch_preview_inner(&state, &[a, b], Some(64), None, false).unwrap();
        assert!(!res.metrics_json.is_empty());
        let preview_path = PathBuf::from(&res.preview_path);
        assert!(preview_path.is_file(), "{}", preview_path.display());
        // The response no longer inlines the PNG; the persisted
        // preview file is the pixel payload (asset-protocol scope covers $TEMP).
        let png_bytes = std::fs::read(&preview_path).unwrap();
        assert_png_magic_at(&png_bytes, 0);
        let img = image::load_from_memory(&png_bytes).unwrap();
        let (w, h) = img.dimensions();
        assert!(w <= 128, "w={w}");
        assert!(h <= 64, "h={h}");
        let img2 = image::open(preview_path).unwrap();
        assert_eq!(img2.dimensions(), (w, h));
    }
    #[test]
    fn stitch_preview_replaces_previous_preview_file() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("cache");
        let settings = settings::UserSettingsV1::default();
        let pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
        let state = AppState {
            legacy: Arc::new(PreviewPathState::default()),
            thumb_cache: std::sync::Mutex::new(ThumbCache::default()),
            settings: Arc::new(Mutex::new(settings)),
            session: Arc::new(Mutex::new(SessionState {
                project_path: None,
                project: blank_project(),
                editor_preview_mode: aurastitch_project::EditorPreviewModeV1::DisplayReferred,
                dirty: false,
                undo: undo::UndoStack::default(),
                last_autosave_at: None,
                last_autosave_bytes: None,
            })),
            launch_context: LaunchContext {
                kind: OpenTargetKind::None,
                path: None,
                message: None,
                restored_session: false,
            },
            jobs: jobs::JobManager::default(),
            pipeline: Arc::new(Mutex::new(pipeline)),
            batch_queues: Arc::new(Mutex::new(BatchQueueRegistry::default())),
            artifact_cache: Arc::new(Mutex::new(None)),
            render_extras: Arc::new(Mutex::new(None)),
            gpu_diagnostics: crate::services::pipeline::new_gpu_diagnostics_slot(),
        };
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");
        write_png(&a, 16, 16, [255, 0, 0, 255]);
        write_png(&b, 16, 16, [0, 255, 0, 255]);
        let res1 =
            stitch_preview_inner(&state, &[a.clone(), b.clone()], Some(16), None, false).unwrap();
        let p1 = PathBuf::from(res1.preview_path);
        assert!(p1.is_file());
        let res2 = stitch_preview_inner(&state, &[a, b], Some(16), None, false).unwrap();
        let p2 = PathBuf::from(res2.preview_path);
        assert!(p2.is_file());
        assert_ne!(p1, p2);
        // Best-effort cleanup: previous preview should be removed.
        assert!(
            !p1.exists(),
            "expected old preview to be removed: {}",
            p1.display()
        );
    }
    /// Test helper: assert the PNG magic bytes at `offset` (and that
    /// there is room for a full magic sequence).
    fn assert_png_magic_at(bytes: &[u8], offset: usize) {
        assert!(
            bytes.len() >= offset + PNG_MAGIC.len(),
            "buffer too short for PNG magic at {offset}: {} bytes",
            bytes.len()
        );
        assert_eq!(
            &bytes[offset..offset + PNG_MAGIC.len()],
            &PNG_MAGIC[..],
            "expected PNG magic bytes at offset {offset}"
        );
    }
    #[test]
    fn load_image_preview_frame_layout_carries_dims_then_png_magic() {
        let png = encode_png(&image::DynamicImage::new_rgba8(3, 2)).unwrap();
        let frame = encode_image_preview_frame_bytes(&png, 640, 480, 3, 2);
        let read_u32 =
            |offset: usize| u32::from_le_bytes(frame[offset..offset + 4].try_into().unwrap());
        assert_eq!(read_u32(0), 640, "original_width");
        assert_eq!(read_u32(4), 480, "original_height");
        assert_eq!(read_u32(8), 3, "preview_width");
        assert_eq!(read_u32(12), 2, "preview_height");
        assert_png_magic_at(&frame, 16);
        let decoded = image::load_from_memory(&frame[16..]).unwrap();
        assert_eq!(decoded.dimensions(), (3, 2));
    }
    #[test]
    fn preview_frame_envelope_roundtrips_meta_and_png_magic_per_image() {
        let base = encode_png(&image::DynamicImage::new_rgba8(4, 1)).unwrap();
        let overlay = encode_png(&image::DynamicImage::new_rgba8(2, 5)).unwrap();
        let frame = encode_preview_frame_bytes(
            &serde_json::json!({
                "width": 7,
                "warnings": ["a", "b"],
                "mask_present": false,
            }),
            &[&base, &overlay],
        )
        .unwrap();
        let meta_len = u32::from_le_bytes(frame[0..4].try_into().unwrap()) as usize;
        assert!(meta_len > 0 && 4 + meta_len < frame.len());
        let meta: serde_json::Value = serde_json::from_slice(&frame[4..4 + meta_len]).unwrap();
        assert_eq!(meta["width"], 7);
        assert_eq!(meta["warnings"][0], "a");
        assert_eq!(meta["mask_present"], false);
        let mut offset = 4 + meta_len;
        for (index, (expected_w, expected_h)) in [(4u32, 1u32), (2, 5)].iter().enumerate() {
            let png_len =
                u32::from_le_bytes(frame[offset..offset + 4].try_into().unwrap()) as usize;
            offset += 4;
            assert_png_magic_at(&frame, offset);
            let decoded = image::load_from_memory(&frame[offset..offset + png_len]).unwrap();
            assert_eq!(
                decoded.dimensions(),
                (*expected_w, *expected_h),
                "image {index} dims"
            );
            offset += png_len;
        }
        assert_eq!(offset, frame.len(), "envelope must end after the last PNG");
    }
    #[test]
    fn pure_png_preview_encoders_start_with_png_magic() {
        // Pure-image commands (e.g. vignetting_get_preview) return the raw
        // encoder output directly.
        let png = encode_png(&image::DynamicImage::new_rgba8(8, 4)).unwrap();
        assert_png_magic_at(&png, 0);
        // Mask overlays go through the shared mask_overlay_png encoder.
        let mask = aurastitch_core::render::MaskImage::new_empty(6, 3);
        let overlay_png = mask_overlay_png(&mask, 0.5).unwrap();
        assert_png_magic_at(&overlay_png, 0);
        let decoded = image::load_from_memory(&overlay_png).unwrap();
        assert_eq!(decoded.dimensions(), (6, 3));
    }
    #[test]
    fn stitch_preview_rejects_invalid_control_points_json() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("cache");
        let state = AppState {
            legacy: Arc::new(PreviewPathState::default()),
            thumb_cache: std::sync::Mutex::new(ThumbCache::default()),
            settings: Arc::new(Mutex::new(settings::UserSettingsV1::default())),
            session: Arc::new(Mutex::new(SessionState {
                project_path: None,
                project: blank_project(),
                editor_preview_mode: aurastitch_project::EditorPreviewModeV1::DisplayReferred,
                dirty: false,
                undo: undo::UndoStack::default(),
                last_autosave_at: None,
                last_autosave_bytes: None,
            })),
            launch_context: LaunchContext {
                kind: OpenTargetKind::None,
                path: None,
                message: None,
                restored_session: false,
            },
            jobs: jobs::JobManager::default(),
            pipeline: Arc::new(Mutex::new(aurastitch_pipeline::Pipeline::new(cache_dir))),
            batch_queues: Arc::new(Mutex::new(BatchQueueRegistry::default())),
            artifact_cache: Arc::new(Mutex::new(None)),
            render_extras: Arc::new(Mutex::new(None)),
            gpu_diagnostics: crate::services::pipeline::new_gpu_diagnostics_slot(),
        };
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");
        write_png(&a, 16, 16, [255, 0, 0, 255]);
        write_png(&b, 16, 16, [0, 255, 0, 255]);
        let err = stitch_preview_inner(
            &state,
            &[a, b],
            Some(16),
            Some("{not json".to_string()),
            false,
        )
        .unwrap_err();
        assert!(err.contains("invalid control_points_json"), "err={err}");
    }

    /// Adapter-absent simulation for the shipped GPU-prefer default: pin a
    /// device id no adapter reports. The render must still succeed (the
    /// automatic CPU fallback), and the run report must carry the renderer's
    /// own requested-but-fell-back telemetry, which the diagnostics slot
    /// surfaces verbatim (Preferences ▸ Advanced readout).
    #[test]
    fn gpu_prefer_with_absent_device_renders_cpu_and_records_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");
        write_png(&a, 64, 32, [255, 0, 0, 255]);
        write_png(&b, 64, 32, [0, 255, 0, 255]);

        // Shipped-default shape: enabled with a pinned device (here one that
        // cannot exist — `request_device` fails deterministically with
        // "requested gpu device not found").
        let prefs = settings::PreferencesV1 {
            gpu_default: settings::GpuDefault::Specific,
            gpu_device_id: Some("wgpu:0000:0000:__no_such_adapter__".to_string()),
            ..Default::default()
        };
        let (gpu_enabled, gpu_device_id) = prefs.resolved_gpu_runtime();
        assert!(gpu_enabled, "specific-with-id resolves to enabled");
        let gpu_device_id = gpu_device_id.expect("pinned id");

        let mut pipeline = aurastitch_pipeline::Pipeline::new(dir.path().join("cache"));
        pipeline.set_gpu_enabled(gpu_enabled);
        pipeline.set_gpu_device_id(Some(gpu_device_id));

        // Two-image spherical project, the same shape the preview flow uses.
        let mut project = blank_project();
        for (id, path) in [(0u32, a.clone()), (1u32, b.clone())] {
            project.images.push(aurastitch_project::ProjectImageV1 {
                id,
                image: aurastitch_project::ImageRef {
                    path,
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
            });
        }
        project.editor.output_width = 64;
        project.editor.output_height = 32;
        // Render gate (same repair as the prefer-default fixture below):
        // solid-color members are deliberately unalignable, so one identity
        // control point links them and the solve keeps the initial identity
        // cameras — rendered pixels and the telemetry assertions are
        // unaffected.
        project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: Some("cp-gpu-prefer-absent".to_string()),
                    image_i: 0,
                    image_j: 1,
                    point_i: [32.0, 16.0],
                    point_j: [32.0, 16.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                }],
            },
        ));

        // The render itself must succeed: fallback is silent for the user.
        let res = pipeline
            .stitch_preview(
                &dir.path().join("p.json"),
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .expect("render succeeds through the CPU fallback");
        assert!(!res.preview_png.is_empty());

        // ...but observable in telemetry: requested, not used, with a reason.
        let gpu = res
            .run_report
            .gpu
            .as_ref()
            .and_then(|g| g.warp_sampling.as_ref());
        let gpu = match gpu {
            Some(gpu) => gpu,
            None => panic!("gpu render must be requested on the shipped prefer default"),
        };
        assert!(gpu.requested, "prefer must request the GPU warp");
        assert!(!gpu.used, "a nonexistent device can never render");
        assert!(
            gpu.fallback_reason
                .as_deref()
                .is_some_and(|r| !r.is_empty()),
            "fallback_reason={:?}",
            gpu.fallback_reason
        );

        // The diagnostics slot surfaces it for the UI readout.
        let slot = crate::services::pipeline::new_gpu_diagnostics_slot();
        crate::services::pipeline::record_gpu_render_diagnostics(&slot, &res.run_report);
        let snap = slot.lock().unwrap().clone().expect("snapshot recorded");
        assert!(snap.requested);
        assert!(!snap.used);
        assert!(snap.fallback_reason.is_some());
        assert_eq!(snap.selected_device_name, None);
    }

    /// With an adapter present and the shipped prefer default (no pinned
    /// device), the desktop render genuinely exercises the GPU warp; on a
    /// machine without any adapter the render still succeeds via the CPU
    /// fallback. Either way the render completes and the telemetry tells the
    /// truth — this is the non-flaky form of the "prefer actually prefers"
    /// gate.
    #[test]
    fn gpu_prefer_default_renders_and_reports_the_honest_path() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");
        write_png(&a, 64, 32, [255, 0, 0, 255]);
        write_png(&b, 64, 32, [0, 255, 0, 255]);

        let prefs = settings::PreferencesV1::default();
        let (gpu_enabled, gpu_device_id) = prefs.resolved_gpu_runtime();
        assert!(gpu_enabled);
        assert_eq!(gpu_device_id, None);

        let mut pipeline = aurastitch_pipeline::Pipeline::new(dir.path().join("cache"));
        pipeline.set_gpu_enabled(gpu_enabled);
        pipeline.set_gpu_device_id(gpu_device_id);

        let mut project = blank_project();
        for (id, path) in [(0u32, a.clone()), (1u32, b.clone())] {
            project.images.push(aurastitch_project::ProjectImageV1 {
                id,
                image: aurastitch_project::ImageRef {
                    path,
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
            });
        }
        project.editor.output_width = 64;
        project.editor.output_height = 32;
        // Render gate: the two members are solid colors (deliberately
        // unalignable — 0 detected features), so the fixture carries explicit
        // manual geometry: one identity control point linking the images so
        // the correspondence graph is connected. The solve keeps the initial
        // identity cameras, so rendered pixels are unchanged from the
        // pre-gate fixture and the telemetry assertions below are unaffected.
        project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: Some("cp-gpu-prefer".to_string()),
                    image_i: 0,
                    image_j: 1,
                    point_i: [32.0, 16.0],
                    point_j: [32.0, 16.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                }],
            },
        ));

        let res = pipeline
            .stitch_preview(
                &dir.path().join("p.json"),
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .expect("prefer render succeeds with or without an adapter");
        assert!(!res.preview_png.is_empty());
        let slot = crate::services::pipeline::new_gpu_diagnostics_slot();
        crate::services::pipeline::record_gpu_render_diagnostics(&slot, &res.run_report);
        let snap = slot.lock().unwrap().clone().expect("snapshot recorded");
        assert!(snap.requested, "prefer must request the GPU warp");
        // Observation (visible with `-- --nocapture`): on adapter-present
        // machines the shipped prefer default must genuinely render on the
        // GPU; adapter-absent machines show the CPU fallback reason instead.
        eprintln!(
            "gpu render path: used={} backend={:?} device={:?} fallback_reason={:?}",
            snap.used, snap.selected_backend, snap.selected_device_name, snap.fallback_reason
        );
    }
}
