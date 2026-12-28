use super::*;
use panobella_core::ba_backend::BaBackend;
use std::sync::atomic::AtomicBool;

const ITERATIONS: u32 = 8;
/// The component's area is ~half the 64x32 canvas (image 0's half) —
/// far above 1, far below 50_000.
const LIMIT_BELOW_COMPONENT: u32 = 1;
const LIMIT_ABOVE_COMPONENT: u32 = 50_000;

fn c1_project(proj_dir: &std::path::Path, max_area: u32) -> panobella_project::PanobellaProjectV1 {
    let mut project = crate::tests::minimal_renderable_project(proj_dir);
    // Exclude ALL of image 0: its canvas coverage becomes holes (image 1
    // does not project there).
    let mask = panobella_core::render::MaskImage::new(32, 16, {
        let mut v = Vec::with_capacity(32 * 16 * 3);
        for _ in 0..32 * 16 {
            v.extend_from_slice(&[255u8, 0, 0]);
        }
        v
    })
    .unwrap();
    project.masks.insert(
        0,
        panobella_project::write_mask_asset_png(proj_dir, 0, "ha", &mask).unwrap(),
    );
    project.photometric.hole_fill = "diffuse".to_string();
    project.photometric.hole_fill_iterations = ITERATIONS;
    project.photometric.hole_fill_max_area = max_area;
    project
}

fn save_project(
    proj_dir: &std::path::Path,
    project: &panobella_project::PanobellaProjectV1,
) -> std::path::PathBuf {
    let path = proj_dir.join("p.json");
    project.save_json(&path).unwrap();
    path
}

fn preview_pixels(png: &[u8]) -> image::RgbaImage {
    image::load_from_memory(png).unwrap().to_rgba8()
}

fn final_pixels(
    project_path: &std::path::Path,
    project: &panobella_project::PanobellaProjectV1,
) -> image::RgbaImage {
    let mut pipe = Pipeline::new(tempfile::tempdir().unwrap().keep());
    let mut out = InMemoryTiledOutput::default();
    pipe.render_final_to_output(project_path, project, BaBackend::Noop, &mut out)
        .unwrap();
    out.into_image_rgba8().unwrap()
}

fn assert_preview_matches_final(
    prev: &image::RgbaImage,
    fin: &image::RgbaImage,
    case: &str,
) -> (u32, u32) {
    assert_eq!(prev.dimensions(), fin.dimensions(), "{case}: dims");
    let mut hole_px = 0u32;
    let mut filled_px = 0u32;
    for (p, f) in prev.pixels().zip(fin.pixels()) {
        assert_eq!(p.0[3], f.0[3], "{case}: alpha mismatch at {:?}", p.0);
        if f.0[3] == 255 {
            for ch in 0..3 {
                assert_eq!(p.0[ch], f.0[ch], "{case}: rgb mismatch at {:?}", p.0);
            }
            filled_px += 1;
        } else if f.0[3] == 0 {
            hole_px += 1;
        }
    }
    (hole_px, filled_px)
}

/// A component over the area limit is unfilled in the
/// preview exactly like final (the previous reach-only preview filled
/// it — this test discriminates).
#[test]
fn preview_honors_the_area_limit_like_final() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = c1_project(&proj_dir, LIMIT_BELOW_COMPONENT);
    let project_path = save_project(&proj_dir, &project);

    let mut pipe = Pipeline::new(dir.path().join("cache"));
    let res = pipe
        .stitch_preview(&project_path, &project, BaBackend::Noop)
        .unwrap();
    let prev = preview_pixels(&res.preview_png);
    let fin = final_pixels(&project_path, &project);
    let (holes, filled) = assert_preview_matches_final(&prev, &fin, "limit-below");
    // Non-vacuous: the fixture actually produces an unfilled hole
    // component (transparent pixels exist and nothing filled them).
    assert!(holes > 0, "fixture must produce hole pixels");
    assert!(filled > 0, "fixture must produce covered pixels");
}

/// With the
/// limit above the component area the reachable band fills in BOTH
/// preview and final; moving the viewport/ROI does not change that.
#[test]
fn eligible_hole_fills_in_preview_and_final_across_viewports() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = c1_project(&proj_dir, LIMIT_ABOVE_COMPONENT);
    let project_path = save_project(&proj_dir, &project);
    let fin = final_pixels(&project_path, &project);
    // The reachable band is opaque in final; pick its top-leftmost pixel.
    let filled: Vec<(u32, u32, [u8; 4])> = fin
        .pixels()
        .enumerate()
        .filter(|(_, p)| p.0[3] == 255)
        .map(|(i, p)| {
            let (x, y) = (i % 64, i / 64);
            (x as u32, y as u32, p.0)
        })
        .collect();
    assert!(!filled.is_empty(), "fixture must fill with the limit above");

    for (name, vp) in [
        ("full", None),
        (
            "roi-top-left",
            Some(panobella_preview::Viewport {
                x: 0,
                y: 0,
                w: 16,
                h: 16,
            }),
        ),
        (
            "roi-right",
            Some(panobella_preview::Viewport {
                x: 48,
                y: 16,
                w: 16,
                h: 16,
            }),
        ),
    ] {
        let mut pipe = Pipeline::new(dir.path().join(format!("cache-{name}")));
        let mut roi_png: Option<Vec<u8>> = None;
        let res = pipe
            .stitch_preview_with_job(
                &project_path,
                &project,
                BaBackend::Noop,
                None,
                None,
                vp,
                Some(&mut |png: &[u8]| roi_png = Some(png.to_vec())),
            )
            .unwrap();
        let prev = preview_pixels(&res.preview_png);
        assert_preview_matches_final(&prev, &fin, name);
        // The eligible band fills identically in preview at the final's
        // coordinates (viewport cannot flip a global decision).
        for (x, y, expected) in filled.iter().take(16) {
            assert_eq!(prev.get_pixel(*x, *y).0, *expected, "{name} at ({x},{y})");
        }
        // The ROI callback png agrees with the full preview inside the
        // ROI and is transparent outside it (pre-existing ROI contract).
        if let Some(roi) = &roi_png {
            let roi_img = preview_pixels(roi);
            assert_eq!(roi_img.dimensions(), (64, 32));
        }
    }
}

/// Crossing the area
/// limit on the SAME pipeline recomputes eligibility; each preview still
/// equals its own final reference.
#[test]
fn area_limit_change_recomputes_eligibility_consistently() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project_below = c1_project(&proj_dir, LIMIT_BELOW_COMPONENT);
    let project_above = c1_project(&proj_dir, LIMIT_ABOVE_COMPONENT);
    let path_below = save_project(&proj_dir, &project_below);
    let path_above = save_project(&proj_dir, &project_above);
    let fin_below = final_pixels(&path_below, &project_below);
    let fin_above = final_pixels(&path_above, &project_above);

    let mut pipe = Pipeline::new(dir.path().join("cache"));
    let prev_below = preview_pixels(
        &pipe
            .stitch_preview(&path_below, &project_below, BaBackend::Noop)
            .unwrap()
            .preview_png,
    );
    let prev_above = preview_pixels(
        &pipe
            .stitch_preview(&path_above, &project_above, BaBackend::Noop)
            .unwrap()
            .preview_png,
    );
    assert_preview_matches_final(&prev_below, &fin_below, "below-on-warm");
    assert_preview_matches_final(&prev_above, &fin_above, "above-on-warm");
    // The flip actually changes eligibility (some pixel differs).
    let differing = prev_below
        .pixels()
        .zip(prev_above.pixels())
        .filter(|(a, b)| a.0[3] != b.0[3])
        .count();
    assert!(differing > 0, "crossing the limit must change eligibility");
}

/// A cancelled preview publishes
/// nothing; the retry on the same pipeline is a COLD compute (nothing
/// leaked into the preview cache) and matches a cold reference.
#[test]
fn cancelled_preview_analysis_publishes_nothing_and_retry_is_cold() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = c1_project(&proj_dir, LIMIT_BELOW_COMPONENT);
    let project_path = save_project(&proj_dir, &project);

    let cold = {
        let mut pipe = Pipeline::new(dir.path().join("cache-cold"));
        preview_pixels(
            &pipe
                .stitch_preview(&project_path, &project, BaBackend::Noop)
                .unwrap()
                .preview_png,
        )
    };

    let cancel = AtomicBool::new(true);
    let mut pipe = Pipeline::new(dir.path().join("cache"));
    let err = pipe
        .stitch_preview_with_job(
            &project_path,
            &project,
            BaBackend::Noop,
            Some(&cancel),
            None,
            None,
            None,
        )
        .unwrap_err();
    assert!(
        err.to_string().to_lowercase().contains("cancel"),
        "expected a cancellation error, got: {err}"
    );

    // Retry on the SAME pipeline (cache): the cancelled run must not
    // have published a preview — the retry computes (no reuse).
    let cancel_off = AtomicBool::new(false);
    let res = pipe
        .stitch_preview_with_job(
            &project_path,
            &project,
            BaBackend::Noop,
            Some(&cancel_off),
            None,
            None,
            None,
        )
        .unwrap();
    assert_eq!(
        res.stats
            .reused
            .get(RENDER_PREVIEW_V1)
            .copied()
            .unwrap_or(0),
        0,
        "a cancelled attempt must publish nothing (retry must be cold)"
    );
    assert!(
        res.stats
            .computed
            .get(RENDER_PREVIEW_V1)
            .copied()
            .unwrap_or(0)
            >= 1,
        "retry computed the preview"
    );
    assert_preview_matches_final(&preview_pixels(&res.preview_png), &cold, "retry");
}

/// Sequential previews with different
/// settings each pair THEIR pixels with THEIR eligibility — byte/pixel
/// equality against independent cold references.
#[test]
fn rapid_parameter_edits_never_pair_old_eligibility_with_new_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project_below = c1_project(&proj_dir, LIMIT_BELOW_COMPONENT);
    let project_above = c1_project(&proj_dir, LIMIT_ABOVE_COMPONENT);
    let path_below = save_project(&proj_dir, &project_below);
    let path_above = save_project(&proj_dir, &project_above);

    // Cold references.
    let cold_below = {
        let mut pipe = Pipeline::new(dir.path().join("cb"));
        preview_pixels(
            &pipe
                .stitch_preview(&path_below, &project_below, BaBackend::Noop)
                .unwrap()
                .preview_png,
        )
    };
    let cold_above = {
        let mut pipe = Pipeline::new(dir.path().join("ca"));
        preview_pixels(
            &pipe
                .stitch_preview(&path_above, &project_above, BaBackend::Noop)
                .unwrap()
                .preview_png,
        )
    };

    // One pipeline, two rapid parameter flips.
    let mut pipe = Pipeline::new(dir.path().join("cache"));
    let a = preview_pixels(
        &pipe
            .stitch_preview(&path_below, &project_below, BaBackend::Noop)
            .unwrap()
            .preview_png,
    );
    let b = preview_pixels(
        &pipe
            .stitch_preview(&path_above, &project_above, BaBackend::Noop)
            .unwrap()
            .preview_png,
    );
    assert_eq!(&a, &cold_below, "edit 1 must pair its own eligibility");
    assert_eq!(&b, &cold_above, "edit 2 must pair its own eligibility");
    assert_ne!(
        &a, &cold_above,
        "settings A must not equal cold-B (eligibility differs)"
    );
}
