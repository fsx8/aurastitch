//! The EMoR response stage.

use super::*;

/// Two overlapping captures of the same scene at different exposures,
/// written through a known gamma so the EMoR fit has real nonlinearity
/// to recover. Reused by the response-fit integration tests below.
fn exposure_pair_project(tmp: &Path) -> aurastitch_project::AuraProjectV1 {
    let a = tmp.join("a.png");
    let b = tmp.join("b.png");
    let (w, h) = (96u32, 64u32);
    let mk = |darken: f32| {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let t = (x as f32) / (w as f32 - 1.0);
                // A smooth mid-tone gradient with gentle curvature.
                let lin = (0.12 + 0.4 * t * t).clamp(0.0, 1.0) * darken;
                let v = aurastitch_core::photometric::linear_to_srgb_u8(lin);
                img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
            }
        }
        image::DynamicImage::ImageRgba8(img)
    };
    mk(1.0).save(&a).unwrap();
    mk(0.7).save(&b).unwrap();

    // Gate: the exposure pair is deliberately untextured (the fit
    // works on smooth gradients), so it carries an explicit identity
    // control point to render (see `minimal_renderable_project`).
    let mut project = minimal_renderable_project(tmp);
    project.editor.output_width = 96;
    project.editor.output_height = 64;
    project
}

/// Opt-in EMoR response stage: the default
/// "srgb" mode never touches the response-fit cache (byte-identical
/// legacy path), the exposure cache key carries the response mode, and
/// "emor" computes + caches the fit and replaces the exposure result.
#[test]
fn response_fit_stage_is_opt_in_and_cached() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = exposure_pair_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    // Default ("srgb") run: no response-fit work at all.
    let mut p = Pipeline::new(cache.clone());
    let r1 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert_eq!(
        r1.stats.computed.get(RESPONSE_FIT_V1).copied().unwrap_or(0),
        0,
        "srgb mode must not run the response fit"
    );
    let srgb_exposure = r1.exposure.gains.clone();
    // Default-path pin: in this preview fixture the
    // single-control-point solve yields cameras with no estimated
    // overlap, so both images solve to the identity gain (anchor =
    // image 0 = component gauge → normalization is a no-op, no clamp
    // binds) and the only multiplier is the default 5500 K white
    // balance. The gauge/clamp reorder and the EMoR stage changes must
    // leave this untouched. (The fitted-path default behavior is pinned
    // by the direct-stage tests below.)
    {
        let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
        for (i, g) in srgb_exposure.iter().enumerate() {
            for (&got, &want) in g.gain_rgb.iter().zip(wb.iter()) {
                assert!(
                    (got - want).abs() < 1e-4,
                    "image {i} gain must be exactly the WB multiplier: {got} vs {want}"
                );
            }
        }
    }

    // emor run: the exposure key changed (response mode is part of it),
    // so exposure recomputes and the fit runs.
    project.photometric.response = "emor".to_string();
    project.save_json(&project_path).unwrap();
    let r2 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(
        r2.stats.computed.get(EXPOSURE_V2).copied().unwrap_or(0) >= 1,
        "response mode must enter the exposure cache key"
    );
    assert!(
        r2.stats.computed.get(RESPONSE_FIT_V1).copied().unwrap_or(0) >= 1,
        "emor mode must run the response fit"
    );
    assert_eq!(r2.exposure.gains.len(), srgb_exposure.len());

    // Identical emor re-run: fit reused from cache.
    let r3 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(
        r3.stats.reused.get(RESPONSE_FIT_V1).copied().unwrap_or(0) >= 1,
        "response fit must be cached: {:?}",
        r3.stats
    );
}

// --- EMoR replacement stage must compose with
// `compute_exposure`'s gain semantics instead of replacing the whole
// gain vector. The old stage emitted `fit.exposure_gains(&excluded)`
// directly, silently dropping the global/per-image white balance and
// the per-image `exposure_gain_rgb` overrides, and ran the fitted
// exposure correction even with `exposure_comp = "off"`. ---

/// In-memory gradient exposure pair (bright `a`, 0.7x `b`) for direct
/// stage calls. Identity cameras give the pair full estimated overlap,
/// so the exposure solve finds a real edge and the fit runs on real
/// data (the single-control-point preview fixture solves cameras whose
/// estimated overlap is below threshold — the fit then degenerates by
/// design and the stage keeps the legacy path, which the opt-in/cached
/// wiring test covers).
fn emor_pair_images() -> Vec<image::DynamicImage> {
    let (w, h) = (96u32, 64u32);
    let mk = |darken: f32| {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let t = (x as f32) / (w as f32 - 1.0);
                let lin = (0.12 + 0.4 * t * t).clamp(0.0, 1.0) * darken;
                let v = aurastitch_core::photometric::linear_to_srgb_u8(lin);
                img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
            }
        }
        image::DynamicImage::ImageRgba8(img)
    };
    vec![mk(1.0), mk(0.7)]
}

fn emor_pair_cameras() -> Vec<aurastitch_core::types::CameraPose> {
    (0..2)
        .map(|_| aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 800.0,
            lens: None,
            ca: None,
            translation: None,
        })
        .collect()
}

fn emor_pair_obs() -> aurastitch_core::observations::schema::ObservationsV2 {
    aurastitch_core::observations::schema::ObservationsV2 {
        version: 2,
        observations: Vec::new(),
        image_sizes: vec![(96, 64), (96, 64)],
        initial_cameras: emor_pair_cameras(),
        lens_groups: Vec::new(),
        image_lens_group_ids: vec!["g".to_string(), "g".to_string()],
        optimize: Default::default(),
        viewpoint_images: Vec::new(),
        rig: None,
    }
}

fn emor_project(tmp: &Path) -> (aurastitch_project::AuraProjectV1, PathBuf) {
    let mut project = exposure_pair_project(tmp);
    project.photometric.response = "emor".to_string();
    let path = tmp.join("p.json");
    project.save_json(&path).unwrap();
    (project, path)
}

/// Run the exposure stage followed by the EMoR correction computation on
/// the in-memory gradient pair (identity cameras: full overlap, real fit)
/// and return the EFFECTIVE corrections — the gains/vignetting the stage
/// then bakes into the pixels (`apply_response_fit_stage` itself returns
/// identity gains; see `emor_stage_bakes_corrections_into_pixels`).
fn run_emor_stage(
    p: &mut Pipeline,
    project: &aurastitch_project::AuraProjectV1,
    images: &mut Vec<image::DynamicImage>,
) -> (
    ExposureResult,
    Option<aurastitch_core::photometric::vignetting::VignettingResult>,
) {
    let cameras = emor_pair_cameras();
    let masks = BTreeMap::new();
    let obs = emor_pair_obs();
    let mut stats = PipelineRunStats::default();
    let exposure = p
        .compute_exposure(project, images, &cameras, &masks, &[], &mut stats)
        .unwrap();
    match p
        .response_fit_corrections(
            project,
            images,
            &cameras,
            &masks,
            &[],
            &obs,
            exposure,
            None,
            &mut stats,
        )
        .unwrap()
    {
        crate::photometric_stage::ResponseFitOutcome::Unchanged(exposure) => (exposure, None),
        crate::photometric_stage::ResponseFitOutcome::Fitted {
            exposure,
            vignetting,
            ..
        } => (exposure, vignetting),
    }
}

/// The stage bakes its corrections into the
/// pixels and re-encodes through the fitted forward response, so it
/// returns identity gains, and the reference image renders back at its own
/// code values (up to the near-neutral 5500 K white balance) instead of
/// being re-encoded with sRGB on top of a non-sRGB linearization.
#[test]
fn emor_stage_bakes_corrections_into_pixels() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (project, _project_path) = emor_project(&proj_dir);

    let mut p = Pipeline::new(dir.path().join("cache"));
    let source = emor_pair_images();
    let mut images = source.clone();
    let cameras = emor_pair_cameras();
    let masks = BTreeMap::new();
    let obs = emor_pair_obs();
    let mut stats = PipelineRunStats::default();
    let exposure = p
        .compute_exposure(&project, &images, &cameras, &masks, &[], &mut stats)
        .unwrap();
    let (res, _v, _) = p
        .apply_response_fit_stage(
            &project,
            &mut images,
            &cameras,
            &masks,
            &[],
            &obs,
            exposure,
            None,
            &mut stats,
        )
        .unwrap();
    for g in &res.gains {
        assert_eq!(g.gain_rgb, [1.0; 3], "corrections must live in the pixels");
    }
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    let src = source[0].to_rgba8();
    let baked = images[0].to_rgb32f();
    let mut worst = 0.0f32;
    for (x, y, px) in src.enumerate_pixels() {
        // Green carries the smallest WB deviation at 5500 K.
        let want = px[1] as f32 / 255.0;
        let got = aurastitch_core::hdr::linear_to_srgb(baked.get_pixel(x, y)[1]);
        worst = worst.max((got - want).abs());
    }
    let wb_slack = (wb[1] - 1.0).abs() + 0.01;
    assert!(
        worst < wb_slack,
        "reference image must round-trip through the fitted curve: worst {worst} (slack {wb_slack})"
    );
}

/// Per-image `exposure_gain_rgb` overrides must survive the EMoR
/// replacement: they are final absolute gains applied after the fitted
/// solve, then multiplied by the white balance (the same precedence the
/// legacy exposure stage applies).
#[test]
fn emor_stage_honors_per_image_gain_override() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (mut project, _project_path) = emor_project(&proj_dir);
    project.images[0].exposure_gain_rgb = Some([2.0, 2.0, 2.0]);

    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut images = emor_pair_images();
    let (res, _v) = run_emor_stage(&mut p, &project, &mut images);
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    for (&got, &want) in res.gains[0].gain_rgb.iter().zip(wb.iter()) {
        assert!(
            (got - 2.0 * want).abs() < 1e-4,
            "override must survive as the final absolute gain (times WB): {got} vs {}",
            2.0 * want
        );
    }
}

/// The global white balance must be applied to the EMoR replacement
/// gains. The fitted gains themselves are achromatic (grayscale inputs,
/// WB not fitted), so the red/blue ratio of the result must equal the
/// WB's red/blue ratio — the old stage emitted pure fitted gains and
/// failed this.
#[test]
fn emor_stage_honors_global_white_balance() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (mut project, _project_path) = emor_project(&proj_dir);
    project.photometric.wb_kelvin = 2000;

    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut images = emor_pair_images();
    let (res, _v) = run_emor_stage(&mut p, &project, &mut images);
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(2000, 0.0);
    let want_ratio = (wb[0] / wb[2]) as f64;
    for (i, g) in res.gains.iter().enumerate() {
        let got_ratio = (g.gain_rgb[0] / g.gain_rgb[2]) as f64;
        assert!(
            (got_ratio - want_ratio).abs() / want_ratio < 1e-3,
            "image {i}: gain ratio {} must carry the 2000 K WB ratio {}",
            got_ratio,
            want_ratio
        );
    }
}

/// `exposure_comp = "off"` freezes the fitted exposure increment at 0:
/// the gains are identity times WB (the response curve still
/// linearizes; the fit still runs for it). The old stage applied the
/// fitted per-image corrections regardless.
#[test]
fn emor_stage_freezes_exposure_when_comp_off() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (mut project, _project_path) = emor_project(&proj_dir);
    project.photometric.exposure_comp = "off".to_string();

    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut images = emor_pair_images();
    let (res, _v) = run_emor_stage(&mut p, &project, &mut images);
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    for (i, g) in res.gains.iter().enumerate() {
        for (&got, &want) in g.gain_rgb.iter().zip(wb.iter()) {
            assert!(
                (got - want).abs() < 1e-4,
                "comp=off must freeze the exposure increment (image {i} ch): {got} vs {want}"
            );
        }
    }
}

/// The fitted gauge must sit on `exposure_reference_id`: with the
/// reference on image 1, that image's gain is exactly identity times WB
/// and the correction lands on image 0.
#[test]
fn emor_stage_respects_reference_gauge() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (mut project, _project_path) = emor_project(&proj_dir);
    project.photometric.exposure_reference_id = Some(1);

    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut images = emor_pair_images();
    let (res, _v) = run_emor_stage(&mut p, &project, &mut images);
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    for (&got, &want) in res.gains[1].gain_rgb.iter().zip(wb.iter()) {
        assert!(
            (got - want).abs() < 1e-4,
            "reference image gain must be exactly identity times WB: {got} vs {want}"
        );
    }
    // Image 0 is the brighter source: the fitted correction darkens it
    // relative to the reference.
    assert!(
        res.gains[0].gain_rgb[2] < wb[2] * 0.9,
        "non-reference image must carry the correction: {} vs {}",
        res.gains[0].gain_rgb[2],
        wb[2]
    );
}

/// A degenerate fit keeps the legacy exposure path — which already
/// carries the overrides and white balance — so a fallback must not
/// lose user gains either. Forcing the fallback by excluding image 1
/// leaves no sample pairs for the fit.
#[test]
fn emor_stage_degenerate_fit_fallback_preserves_overrides() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (mut project, _project_path) = emor_project(&proj_dir);
    project.images[0].exposure_gain_rgb = Some([2.0, 2.0, 2.0]);
    project.photometric.excluded_images = Some(vec![1]);

    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut images = emor_pair_images();
    let (res, _v) = run_emor_stage(&mut p, &project, &mut images);
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    for ((&got_override, &want), (&got_excluded, _)) in res.gains[0]
        .gain_rgb
        .iter()
        .zip(wb.iter())
        .zip(res.gains[1].gain_rgb.iter().zip(wb.iter()))
    {
        assert!(
            (got_override - 2.0 * want).abs() < 1e-4,
            "fallback must preserve the override: {got_override} vs {}",
            2.0 * want
        );
        assert!(
            (got_excluded - want).abs() < 1e-4,
            "excluded image keeps identity gain times WB: {got_excluded} vs {want}"
        );
    }
}

/// The fit's exposure prior must be seeded from exposure-only gains:
/// the seed derivation divides the pipeline exposure result's
/// white-balance multipliers back out, so the same exposure solve under
/// two different per-image white balances yields identical seeds (and
/// therefore identical fits). The old stage seeded from the WB-tinted
/// gains directly, shifting image 1's prior by ~0.72 EV here.
#[test]
fn response_fit_seed_ignores_white_balance() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = exposure_pair_project(&proj_dir);
    project.photometric.response = "emor".to_string();

    // Exposure-only solved gains for the 0.7x pair (anchor image 0).
    let exposure_only: Vec<[f32; 3]> = vec![[1.0, 1.0, 1.0], [1.0 / 0.7; 3]];
    // Per-image WB: image 0 at 5500 K, image 1 at 2000 K — chosen so
    // the two WB gain MEANS differ strongly (0.86 vs 0.42).
    project.images[1].wb_kelvin_offset = -3500;
    let wb0 = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    let wb1 = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(2000, 0.0);
    let exposure_wb = ExposureResult {
        gains: exposure_only
            .iter()
            .zip([wb0, wb1])
            .map(|(g, w)| aurastitch_core::photometric::exposure::ImageGain {
                gain_rgb: [g[0] * w[0], g[1] * w[1], g[2] * w[2]],
                enabled: true,
                group_id: None,
            })
            .collect(),
        warnings: Vec::new(),
        edges_used: vec![(0, 1)],
    };

    let seeds = response_fit_seed_gains(&project, &exposure_wb);
    assert_eq!(seeds.len(), 2);
    for (i, (seed, want)) in seeds.iter().zip(&exposure_only).enumerate() {
        for (&got, &expect) in seed.gain_rgb.iter().zip(want.iter()) {
            assert!(
                (got - expect).abs() < 1e-4,
                "image {i} seed must be exposure-only (WB divided out): {got} vs {expect}"
            );
        }
    }
}

#[test]
fn run_report_records_io_hit_rate_memory_and_disable_flag() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache.clone());
    let r1 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r1.run_report.collection.enabled);
    assert!(
        r1.run_report
            .memory_estimate_bytes
            .estimated_peak_working_set
            > 0,
        "expected memory estimate"
    );

    let r2 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(!r2.run_report.cache_hit_rate.is_empty());
    assert!(!r2.run_report.io.read_bytes.is_empty());

    p.set_metrics_enabled(false);
    let r3 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(!r3.run_report.collection.enabled);
    assert!(r3.run_report.timings_ms.stages.is_empty());
}

#[test]
fn preview_memory_budget_decision_is_surfaced_in_run_report() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    p.set_memory_budget_bytes(Some(64 * 1024 * 1024));
    p.set_preview_render_tile_size(512);
    let r = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();

    assert!(r
        .run_report
        .pipeline
        .contains_key("budget:preview_tile_size"));
    assert!(r
        .run_report
        .pipeline
        .contains_key("budget:preview_estimated_peak_bytes"));
}

#[test]
fn preview_memory_budget_errors_when_cap_is_impossibly_low() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    p.set_memory_budget_bytes(Some(1024));
    let err = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap_err();
    assert!(format!("{err:#}").contains("preview memory cap too low"));
}

/// The final render stage must fail fast — with a clear error, before any
/// canvas allocation — when the configured RAM cap cannot fit the output,
/// and must render normally when the cap is adequate.
#[test]
fn final_render_memory_budget_fails_fast_on_impossible_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    write_textured_pair(&job);
    let mut project = two_image_project_with_cps();
    project.images[0].image.path = job.join("a.png");
    project.images[1].image.path = job.join("b.png");
    project.images[0].image.content_hash = None;
    project.images[1].image.content_hash = None;
    // A 40000x20000 RGBA8 canvas needs ~3.2 GB; the 16 MB cap cannot fit.
    project.editor.output_width = 40000;
    project.editor.output_height = 20000;
    let project_path = job.join("project.json");
    project.save_json(&project_path).unwrap();

    let mut pipeline = Pipeline::new(tmp.path().join("cache"));
    pipeline.set_gpu_enabled(false);
    pipeline.set_memory_budget_bytes(Some(16 * 1024 * 1024));
    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    let err = pipeline
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .expect_err("impossible memory cap must fail the render");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("memory cap too low"),
        "expected a memory-cap error, got: {msg}"
    );
}

#[test]
fn final_render_memory_budget_renders_when_cap_is_adequate() {
    let tmp = tempfile::tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    write_textured_pair(&job);
    let mut project = two_image_project_with_cps();
    project.images[0].image.path = job.join("a.png");
    project.images[1].image.path = job.join("b.png");
    project.images[0].image.content_hash = None;
    project.images[1].image.content_hash = None;
    let project_path = job.join("project.json");
    project.save_json(&project_path).unwrap();

    let capped = render_final_image(
        &tmp.path().join("cache"),
        &project_path,
        Some(1024 * 1024 * 1024),
    );
    let uncapped = render_final_image(&tmp.path().join("cache-uncapped"), &project_path, None);
    assert_shows_a_picture(&uncapped);
    assert!(capped == uncapped, "the cap must not change the pixels");
}

fn write_textured_pair(dir: &std::path::Path) {
    let mut img = image::RgbaImage::new(128, 64);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x ^ y) & 0xFF) as u8;
            img.put_pixel(x, y, image::Rgba([v, 255 - v, (v / 2) ^ 0x5A, 255]));
        }
    }
    img.save(dir.join("a.png")).unwrap();
    img.save(dir.join("b.png")).unwrap();
}
