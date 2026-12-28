//! The seam stage, its cache and its pins.

use super::*;

// ---
// ADR-0032: the interactive re-solve latency measurement (the
// M4/E4 gate data). #[ignore]d: it is a benchmark, not a regression gate
// — run explicitly with
//   cargo test -j 2 -p aurastitch-pipeline seam_latency -- --ignored --nocapture
//
// Measures the pipeline's `compute_seam` boundary (the exact span
// `render_pipeline.rs` records as `seam_ms`) cold-cache, free vs a typical
// band-constraint edit (~2% of output pixels pinned), at the reference canvas
// classes. DEBUG numbers: release is expected to be substantially faster.
#[test]
#[ignore = "E3 latency measurement; run with --ignored --nocapture"]
fn seam_latency_measurements() {
    let all_sizes: [(&str, u32, u32); 4] = [
        ("pe_preview_640x320_0.2MP", 640, 320),
        ("two_mp_1600x800", 1600, 800),
        ("eight_mp_3200x1600", 3200, 1600),
        ("twentyfour_mp_6000x3000", 6000, 3000),
    ];
    // Calibration/CI escape hatch: cap the largest measured canvas.
    let max_mp: f64 = std::env::var("AURASTITCH_SEAM_LATENCY_MAX_MP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(f64::INFINITY);
    let sizes: Vec<(&str, u32, u32)> = all_sizes
        .into_iter()
        .filter(|(_, w, h)| (*w as f64 * *h as f64) / 1_000_000.0 <= max_mp)
        .collect();
    println!("| canvas | pixels | solve | seam_ms (3 runs) |");
    println!("|---|---|---|---|");
    let repeats = |w: u32, h: u32| {
        if (w as u64 * h as u64) <= 4_000_000 {
            3
        } else {
            // Large canvases: a single cold run each keeps the whole
            // sweep within the machine-stability budget.
            1
        }
    };
    for (name, w, h) in sizes {
        for variant in ["free", "constrained"] {
            let mut runs: Vec<u128> = Vec::new();
            for _ in 0..repeats(w, h) {
                runs.push(self::run_one_seam_latency(w, h, variant == "constrained"));
            }
            runs.sort();
            println!(
                "| {} | {}x{} ({:.1} MP) | {} | {:?} ms |",
                name,
                w,
                h,
                (w as f64 * h as f64) / 1_000_000.0,
                variant,
                runs
            );
        }
    }
}

// One cold-cache `compute_seam` at `w x h`, free or band-constrained.
// Returns the elapsed milliseconds.
fn run_one_seam_latency(w: u32, h: u32, constrained: bool) -> u128 {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_project(&proj_dir);
    project.photometric.seam = "on".to_string();
    project.editor.output_width = w;
    project.editor.output_height = h;

    let images: Vec<image::DynamicImage> = (0..4)
        .map(|i| {
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                512,
                256,
                image::Rgba([40 + i * 30, 96, 160, 255]),
            ))
        })
        .collect();

    if constrained {
        // A typical ownership stroke: a vertical band (~2% of pixels)
        // pinned to image 2, authored at the base canvas resolution.
        let band_x0 = w / 3;
        let band_w = (w / 50).max(1);
        let mut pins = vec![0u16; w as usize * h as usize];
        for y in 0..h {
            for x in band_x0..(band_x0 + band_w).min(w) {
                pins[(y as usize) * (w as usize) + (x as usize)] = 3; // label 2
            }
        }
        let raster = aurastitch_project::SeamConstraintRasterV1 {
            canvas_width: w,
            canvas_height: h,
            pins,
        };
        project.seam_constraints =
            Some(aurastitch_project::write_seam_constraint_asset_png(&proj_dir, &raster).unwrap());
    }

    // Four identical cameras with short focal keep the full output
    // covered by every image (same coverage trick as the core
    // fixtures); the solve cost is what is under measurement, not the
    // exact label shape.
    let focal = (w as f64) / 4.0;
    let cam = aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: focal,
        lens: None,
        ca: None,
        translation: None,
    };
    let cameras = vec![cam; 4];
    let exposure = ExposureResult {
        gains: vec![aurastitch_core::photometric::exposure::ImageGain::default(); 4],
        warnings: Vec::new(),
        edges_used: Vec::new(),
    };
    let masks = BTreeMap::new();

    // Cold cache: a fresh pipeline (fresh cache dir) per run.
    let cache_dir = dir.path().join(format!("cache-{w}-{h}-{constrained}"));
    let mut pipeline = Pipeline::new(cache_dir);
    let mut stats = PipelineRunStats::default();

    let t = std::time::Instant::now();
    let seam = pipeline
        .compute_seam(
            &proj_dir,
            &project,
            &images,
            &cameras,
            &masks,
            &exposure,
            None,
            None,
            &mut stats,
            &mut Vec::new(),
        )
        .unwrap();
    let elapsed = t.elapsed().as_millis();
    assert!(seam.is_some(), "seam must compute at {w}x{h}");
    elapsed
}

fn cache_path(cache_root: &Path, namespace: &str, key: &CacheKey, ext: &str) -> PathBuf {
    let shard = &key.0[0..2];
    cache_root
        .join(shard)
        .join(format!("{namespace}_{}.{}", key.0, ext))
}

#[test]
fn seam_cache_is_binary_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.seam = "on".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache.clone());
    let r = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r.seam.is_some());

    let seam_sig = p
        .plugins
        .seam_by_id_with_api(
            project.photometric.seam_mode.as_str(),
            aurastitch_plugins::SEAM_FINDER_API_MAJOR,
        )
        .unwrap()
        .descriptor
        .cache_signature(aurastitch_plugins::SEAM_FINDER_API_MAJOR);

    let project = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    let seam_key = key_for_seam(
        &project,
        &[],
        &r.cameras,
        &BTreeMap::new(),
        &r.exposure,
        None,
        None,
        seam_sig.as_str(),
        None,
    )
    .unwrap();
    assert!(p.cache.exists("seam", &seam_key, "bin"));
    let bytes = p
        .cache
        .get_bytes("seam", &seam_key, "bin")
        .unwrap()
        .unwrap();
    let decoded = decode_seam_map(&bytes).unwrap();
    assert_eq!(decoded.dimensions(), project.editor.output_size());
}

#[test]
fn invalid_seam_bin_is_treated_as_cache_miss() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.seam = "on".to_string();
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

    let seam_sig = p
        .plugins
        .seam_by_id_with_api(
            project.photometric.seam_mode.as_str(),
            aurastitch_plugins::SEAM_FINDER_API_MAJOR,
        )
        .unwrap()
        .descriptor
        .cache_signature(aurastitch_plugins::SEAM_FINDER_API_MAJOR);
    let project = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    let seam_key = key_for_seam(
        &project,
        &[],
        &r1.cameras,
        &BTreeMap::new(),
        &r1.exposure,
        None,
        None,
        seam_sig.as_str(),
        None,
    )
    .unwrap();
    let seam_path = cache_path(&cache, "seam", &seam_key, "bin");
    std::fs::write(&seam_path, vec![0u8]).unwrap();

    let r2 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r2.stats.computed.get(SEAM_V2).copied().unwrap_or(0) >= 1);
    let bytes = std::fs::read(&seam_path).unwrap();
    let decoded = decode_seam_map(&bytes).unwrap();
    assert_eq!(decoded.dimensions(), project.editor.output_size());
}

#[test]
fn seam_json_cache_is_migrated_to_bin() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.seam = "on".to_string();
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
    let seam = r1.seam.clone().unwrap();

    let seam_sig = p
        .plugins
        .seam_by_id_with_api(
            project.photometric.seam_mode.as_str(),
            aurastitch_plugins::SEAM_FINDER_API_MAJOR,
        )
        .unwrap()
        .descriptor
        .cache_signature(aurastitch_plugins::SEAM_FINDER_API_MAJOR);
    let project = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    let seam_key = key_for_seam(
        &project,
        &[],
        &r1.cameras,
        &BTreeMap::new(),
        &r1.exposure,
        None,
        None,
        seam_sig.as_str(),
        None,
    )
    .unwrap();
    // Delete binary, keep JSON so we exercise the fallback/migration path.
    let seam_path = cache_path(&cache, "seam", &seam_key, "bin");
    let _ = std::fs::remove_file(&seam_path);
    let _ = p.cache.put_json("seam", &seam_key, &seam).unwrap();

    let r2 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r2.stats.reused.get(SEAM_V2).copied().unwrap_or(0) >= 1);
    assert!(
        std::fs::read(&seam_path).is_ok(),
        "expected bin seam to be written"
    );
}

/// Pipeline-level invalidation: painting constraints re-computes the seam
/// stage alone; an unchanged layer reuses; constraint edits never touch
/// stored camera solutions (the seam constraints are absent from the
/// camera-solution inputs hash by construction).
#[test]
fn constraint_edit_recomputes_only_the_seam_stage() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.seam = "on".to_string();
    // Constraints require the optimum (graphcut) seam mode; the simple
    // finder ignores them by contract.
    project.photometric.seam_mode = "graphcut".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    let r1 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r1.seam.is_some());
    assert!(r1.stats.computed.get(SEAM_V2).copied().unwrap_or(0) >= 1);
    let cameras_before = r1.cameras.clone();

    // Paint constraints over the whole base canvas, pinned to image 1.
    let (out_w, out_h) = project.editor.output_size();
    let raster = aurastitch_project::SeamConstraintRasterV1 {
        canvas_width: out_w,
        canvas_height: out_h,
        pins: vec![2u16; (out_w * out_h) as usize],
    };
    let sc = aurastitch_project::write_seam_constraint_asset_png(&proj_dir, &raster).unwrap();
    let mut painted = project.clone();
    painted.seam_constraints = Some(sc);
    painted.save_json(&project_path).unwrap();

    let r2 = p
        .stitch_preview(
            &project_path,
            &painted,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(
        r2.stats.computed.get(SEAM_V2).copied().unwrap_or(0) >= 1,
        "editing constraints must recompute the seam stage"
    );
    // The pins are honored end to end through the pipeline.
    let seam = r2.seam.as_ref().unwrap();
    match seam {
        SeamMap::LabelMap { labels, .. } => {
            assert!(
                labels.contains(&1) && labels.iter().all(|&l| l != 0),
                "pinned whole-canvas constraints must own every covered pixel as image 1"
            );
        }
    }

    // Unchanged layer: the seam stage reuses.
    let r3 = p
        .stitch_preview(
            &project_path,
            &painted,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(
        r3.stats.reused.get(SEAM_V2).copied().unwrap_or(0) >= 1,
        "an unchanged constraint layer must reuse the seam stage"
    );

    // Constraint edits never invalidate stored camera solutions.
    assert_eq!(
        r2.cameras, cameras_before,
        "constraint edits must not move the camera solve"
    );
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&painted),
        String::new()
    );
    let mut edited_like_pose_edit = painted.clone();
    edited_like_pose_edit.seam_constraints = None;
    assert_eq!(
        aurastitch_project::camera_solution_inputs_hash(&painted),
        aurastitch_project::camera_solution_inputs_hash(&edited_like_pose_edit),
        "seam constraints must not enter the camera-solution inputs hash"
    );

    // Erasing the constraints (back to a constraint-free project)
    // returns to the original seam key family: the seam is recomputed
    // (different key) and then reused.
    let mut erased = project.clone();
    erased.seam_constraints = None;
    erased.save_json(&project_path).unwrap();
    let r4 = p
        .stitch_preview(
            &project_path,
            &erased,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(
        r4.stats.computed.get(SEAM_V2).copied().unwrap_or(0) >= 1
            || r4.stats.reused.get(SEAM_V2).copied().unwrap_or(0) >= 1
    );
}

#[test]
fn seam_off_pins_warning_rides_the_run_report_warnings_channel() {
    // Blend-priority deferred item: the seam-off pins warning must not
    // only hit the tracing log — `compute_seam` feeds the caller's
    // warnings vec, which the preview/stereo/final-run flows surface as
    // `RunReport::warnings` (the same channel the rotation-fit and
    // straightening warnings use).
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));

    let mut project = aurastitch_project::samples::fixture_project(Vec::new());
    project.editor.output_width = 32;
    project.editor.output_height = 24;
    project.photometric.seam = "off".to_string();
    project.seam_constraints = Some(aurastitch_project::SeamConstraintsV1 {
        canvas_width: 32,
        canvas_height: 24,
        layer: aurastitch_project::SeamConstraintLayerRefV1 {
            path: PathBuf::from("assets/seam_constraints.png"),
            content_hash: None,
            width: None,
            height: None,
        },
        image_map: None,
    });

    let empty: Vec<image::DynamicImage> = Vec::new();
    let cameras: Vec<aurastitch_core::types::CameraPose> = Vec::new();
    let masks = BTreeMap::new();
    let exposure = ExposureResult {
        gains: Vec::new(),
        warnings: Vec::new(),
        edges_used: Vec::new(),
    };
    let mut warnings: Vec<String> = Vec::new();
    let seam = pipeline
        .compute_seam(
            dir.path(),
            &project,
            &empty,
            &cameras,
            &masks,
            &exposure,
            None,
            None,
            &mut PipelineRunStats::default(),
            &mut warnings,
        )
        .unwrap();

    assert!(seam.is_none(), "seam off returns no map");
    assert_eq!(
        warnings,
        vec![Pipeline::seam_constraints_ignored_warning()],
        "the warning must land in the caller's run-report channel"
    );

    // No constraints, no warning (default behavior unchanged).
    project.seam_constraints = None;
    let mut warnings: Vec<String> = Vec::new();
    let seam = pipeline
        .compute_seam(
            dir.path(),
            &project,
            &empty,
            &cameras,
            &masks,
            &exposure,
            None,
            None,
            &mut PipelineRunStats::default(),
            &mut warnings,
        )
        .unwrap();
    assert!(seam.is_none());
    assert!(warnings.is_empty());
}
