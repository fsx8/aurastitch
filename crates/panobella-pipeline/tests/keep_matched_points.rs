//! What the desktop's align job relies on: a solution holds for the included
//! photos, and the points of an alignment stay with the project.

use panobella_core::alignment::Watch;
use panobella_core::ba_backend::BaBackend;
use panobella_core::control_points::{ControlPoint, ControlPoints};
use panobella_pipeline::{
    forget_auto_points, include_unplaced, is_auto_point, Pipeline, PreviewResult, UnplacedPhoto,
};
use panobella_project::{
    build_camera_solution, camera_solution_is_current, project_enabled_only, PanobellaProjectV1,
    UnplacedReasonV1,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn boats() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../panobella-tests/datasets/real-boat")
        .canonicalize()
        .unwrap()
}

/// A project as saved before this test was written, next to its photos.
fn saved(name: &str) -> PanobellaProjectV1 {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../panobella-project/tests/fixtures/projects/saved_2026_12")
        .join(format!("{name}.json"));
    let mut project = PanobellaProjectV1::load_json(&path).unwrap();
    // The renders here only show whether anything is solved.
    project.editor = Default::default();
    project.editor.output_width = 256;
    project.editor.output_height = 128;
    project
}

struct Bench {
    pipeline: Pipeline,
    path: PathBuf,
    unplaced: Vec<UnplacedPhoto>,
    _cache: tempfile::TempDir,
}

impl Bench {
    fn new() -> Self {
        let cache = tempfile::tempdir().unwrap();
        Self {
            pipeline: Pipeline::new(cache.path().to_path_buf()),
            path: boats().join("project.json"),
            unplaced: Vec::new(),
            _cache: cache,
        }
    }

    fn preview(&mut self, project: &PanobellaProjectV1) -> PreviewResult {
        let project = project_enabled_only(project).0;
        self.pipeline
            .stitch_preview(&self.path, &project, BaBackend::InProcess)
            .unwrap()
    }

    /// The align job without its bookkeeping.
    fn align(&mut self, project: &mut PanobellaProjectV1) -> f64 {
        let matched = self
            .pipeline
            .match_new_photos(&self.path, project, &Watch::default())
            .unwrap();
        self.unplaced = matched.unplaced;
        project.camera_solution = None;
        let included = project_enabled_only(project).0;
        let result = self
            .pipeline
            .stitch_preview_of_loaded(
                &self.path,
                &included,
                matched.loaded,
                BaBackend::InProcess,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let error = result.mean_reprojection_error_px.unwrap();
        project.camera_solution = build_camera_solution(project, &result.cameras, "test", error);
        assert!(camera_solution_is_current(project));
        error
    }
}

fn solved_again(result: &PreviewResult) -> bool {
    result.stats.computed.contains_key("ba:v2") || result.stats.reused.contains_key("ba:v2")
}

fn points(project: &PanobellaProjectV1) -> &Vec<ControlPoint> {
    match &project.control_points {
        Some(ControlPoints::V1(cps)) => &cps.points,
        _ => panic!("the project has no points"),
    }
}

fn points_mut(project: &mut PanobellaProjectV1) -> &mut Vec<ControlPoint> {
    match project.control_points.as_mut() {
        Some(ControlPoints::V1(cps)) => &mut cps.points,
        _ => panic!("the project has no points"),
    }
}

/// A project of the first `n` boats without points and positions.
fn unaligned(n: usize) -> PanobellaProjectV1 {
    let mut project = saved("desktop_aligned");
    project.camera_solution = None;
    project.images.truncate(n);
    project
}

#[test]
fn projects_saved_before_render_from_their_stored_positions() {
    for name in [
        "cli_aligned",
        "desktop_excluded_photo",
        "desktop_lens_groups_excluded_photo",
        "edited_points_aligned_excluded_photo",
    ] {
        let project = saved(name);
        let stored = project.camera_solution.clone().unwrap();
        let result = Bench::new().preview(&project);
        assert!(!solved_again(&result), "{name} was solved again");
        let included = project.images.iter().filter(|i| i.enabled);
        for (image, camera) in included.zip(&result.cameras) {
            assert_eq!(
                camera.rotation, stored.poses[&image.id].rotation,
                "{name}: photo {}",
                image.id
            );
        }
    }
    let edited = saved("edited_points_not_aligned");
    assert!(solved_again(&Bench::new().preview(&edited)));
}

#[test]
fn matched_points_stay_and_previews_do_not_solve_again() {
    let mut bench = Bench::new();
    let mut project = unaligned(4);
    let automatic = bench.preview(&project).mean_reprojection_error_px.unwrap();
    let stored = bench.align(&mut project);
    assert!(
        (automatic - stored).abs() < 0.2,
        "{automatic} px without the points, {stored} px from them"
    );
    assert!(points(&project).len() > 50);
    assert!(points(&project).iter().all(is_auto_point));

    // Saved and opened again, in a fresh cache.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.json");
    project.save_json(&file).unwrap();
    let opened = PanobellaProjectV1::load_json(&file).unwrap();
    assert!(camera_solution_is_current(&opened));
    assert!(!solved_again(&Bench::new().preview(&opened)));

    // Leaving a photo out keeps the others where they are, and so does
    // taking it back.
    project.images[3].enabled = false;
    assert!(camera_solution_is_current(&project));
    assert!(!solved_again(&Bench::new().preview(&project)));
    project.images[3].enabled = true;
    assert!(camera_solution_is_current(&project));
}

#[test]
fn a_new_photo_is_matched_and_a_removed_point_stays_away() {
    let mut bench = Bench::new();
    let all = unaligned(5);
    let mut project = unaligned(4);
    bench.align(&mut project);

    let removed = points_mut(&mut project).remove(7);
    let mut own = points(&project)[0].clone();
    own.id = Some("by hand".into());
    own.point_i[0] += 0.25;
    points_mut(&mut project).push(own.clone());
    let before = points(&project).clone();

    // Nothing new: nothing is matched.
    assert!(bench
        .pipeline
        .match_new_photos(&bench.path, &mut project, &Watch::default())
        .unwrap()
        .loaded
        .is_none());
    assert_eq!(points(&project), &before);

    project.images.push(all.images[4].clone());
    assert!(!camera_solution_is_current(&project), "it has no position");
    bench.align(&mut project);
    let after = points(&project);
    assert_eq!(after[..before.len()], before[..]);
    let added = &after[before.len()..];
    assert!(added.len() > 20, "{} points for the new photo", added.len());
    assert!(added.iter().all(|p| p.image_i == 4 || p.image_j == 4));
    let ids: std::collections::BTreeSet<_> = after.iter().filter_map(|p| p.id.clone()).collect();
    assert_eq!(ids.len(), after.len(), "every id is used once");
    assert!(after.iter().all(|p| p.point_i != removed.point_i));

    // Starting again matches everything, and keeps what was set by hand.
    forget_auto_points(&mut project);
    assert_eq!(points(&project), &vec![own.clone()]);
    project.camera_solution = None;
    bench.align(&mut project);
    assert!(points(&project).contains(&own));
    assert!(points(&project)
        .iter()
        .any(|p| p.point_i == removed.point_i));
}

/// `project` with one more photo at `at`, which is not of the harbour.
fn with_stranger(
    mut project: PanobellaProjectV1,
    at: usize,
    dir: &Path,
    blurred: bool,
) -> PanobellaProjectV1 {
    let (w, h) = image::image_dimensions(boats().join(&project.images[0].image.path)).unwrap();
    let photo = if blurred {
        image::RgbImage::from_fn(w, h, |x, _| image::Rgb([90 + (x * 60 / w) as u8; 3]))
    } else {
        let mut state = 7u32;
        let noise = image::RgbImage::from_fn(w / 6, h / 6, |_, _| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgb([(state >> 24) as u8; 3])
        });
        image::imageops::resize(&noise, w, h, image::imageops::FilterType::Nearest)
    };
    let path = dir.join(format!("stranger_{blurred}.png"));
    photo.save(&path).unwrap();
    let mut stranger = project.images[0].clone();
    stranger.image.path = path;
    stranger.image.content_hash = None;
    project.images.insert(at, stranger);
    for (id, image) in (0..).zip(&mut project.images) {
        image.id = id;
    }
    project
}

#[test]
fn a_photo_that_does_not_connect_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    for (at, blurred, reason) in [
        (3, false, UnplacedReasonV1::NoOverlap),
        (1, true, UnplacedReasonV1::Blurred),
    ] {
        let mut bench = Bench::new();
        let mut plain = unaligned(3);
        let error = bench.align(&mut plain);
        assert!(bench.unplaced.is_empty());

        let mut project = with_stranger(unaligned(3), at, dir.path(), blurred);
        let with_error = bench.align(&mut project);
        assert_eq!(bench.unplaced.len(), 1);
        assert_eq!(bench.unplaced[0].image_id, at as u32);
        assert_eq!(bench.unplaced[0].reason, reason);
        assert_eq!(project.images[at].unplaced, Some(reason));
        assert!(!project.images[at].enabled);
        assert!(points(&project)
            .iter()
            .all(|p| p.image_i != at as u32 && p.image_j != at as u32));
        assert!((with_error - error).abs() < 0.2, "{with_error} {error}");
        assert!(!solved_again(&bench.preview(&project)));

        // Saved and opened again it is still known why.
        let file = dir.path().join("project.json");
        project.save_json(&file).unwrap();
        let mut project = PanobellaProjectV1::load_json(&file).unwrap();
        assert_eq!(project.images[at].unplaced, Some(reason));

        // The next run tries it again and keeps the points of the others.
        let before = points(&project).len();
        include_unplaced(&mut project);
        assert!(project.images[at].enabled);
        bench.align(&mut project);
        assert_eq!(project.images[at].unplaced, Some(reason));
        assert_eq!(points(&project).len(), before);
    }
}

#[test]
fn a_photo_with_one_point_left_is_left_out_without_a_search() {
    let mut bench = Bench::new();
    let mut project = unaligned(3);
    bench.align(&mut project);
    let of_the_last = |p: &ControlPoint| p.image_i == 2 || p.image_j == 2;
    let kept = points(&project).iter().find(|p| of_the_last(p)).cloned();
    points_mut(&mut project).retain(|p| !of_the_last(p));
    points_mut(&mut project).extend(kept);
    bench.align(&mut project);
    assert_eq!(bench.unplaced.len(), 1);
    assert_eq!(bench.unplaced[0].reason, UnplacedReasonV1::FewPoints);
    assert_eq!(bench.unplaced[0].points, 1);
    assert!(bench.unplaced[0].best_pair.is_some());
}

#[test]
fn photos_that_share_nothing_say_so() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = with_stranger(unaligned(1), 1, dir.path(), false);
    let mut bench = Bench::new();
    let error = bench
        .pipeline
        .match_new_photos(&bench.path, &mut project, &Watch::default())
        .err()
        .expect("nothing connects");
    assert!(
        error.to_string().contains("could not be aligned"),
        "{error:#}"
    );
    assert!(project.images.iter().all(|i| i.enabled));
}

#[test]
fn a_closer_search_connects_a_photo_or_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut bench = Bench::new();
    let mut project = with_stranger(unaligned(4), 4, dir.path(), false);
    for i in [2, 4] {
        project.images[i].enabled = false;
        project.images[i].unplaced = Some(UnplacedReasonV1::FewPoints);
    }
    bench.align(&mut project);
    let before = serde_json::to_value(&project).unwrap();
    let old_points = points(&project).len();

    let found = bench
        .pipeline
        .search_closer(&bench.path, &mut project, 4, &Watch::default())
        .unwrap();
    assert!(!found.connected && found.loaded.is_none());
    assert_eq!(serde_json::to_value(&project).unwrap(), before);

    let found = bench
        .pipeline
        .search_closer(&bench.path, &mut project, 2, &Watch::default())
        .unwrap();
    assert!(found.connected && found.loaded.is_some());
    assert!([1, 3].contains(&found.best_pair.unwrap()));
    assert!(found.points >= 10);
    assert!(project.images[2].enabled && project.images[2].unplaced.is_none());
    // The other photos keep their points; every new one is of this photo.
    assert!(points(&project)[old_points..]
        .iter()
        .all(|p| p.image_i == 2 || p.image_j == 2));
    assert!(bench.align(&mut project) < 2.0);
    assert!(bench.unplaced.is_empty());
}

#[test]
fn a_blurred_photo_is_told_from_one_without_detail() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = unaligned(4);
    let photo = image::open(boats().join(&project.images[3].image.path)).unwrap();
    // The outer part of the last photo does not reach the one before it.
    let w = photo.width() * 2 / 5;
    let outer = photo.crop_imm(photo.width() - w, 0, w, photo.height());
    for (blur, reason) in [
        (false, UnplacedReasonV1::NoOverlap),
        (true, UnplacedReasonV1::Blurred),
    ] {
        let path = dir.path().join(format!("outer_{blur}.png"));
        let outer = if blur { outer.blur(6.0) } else { outer.clone() };
        outer.save(&path).unwrap();
        project.images[3].image.path = path;
        project.images[3].image.content_hash = None;
        let mut bench = Bench::new();
        bench.align(&mut project.clone());
        let found: Vec<_> = bench
            .unplaced
            .iter()
            .map(|u| (u.image_id, u.reason))
            .collect();
        assert_eq!(found, [(3, reason)]);
    }
}

/// Six full-size photos, or those of `PANOBELLA_CANCEL_SET`.
fn slow_set() -> PanobellaProjectV1 {
    let dir = std::env::var_os("PANOBELLA_CANCEL_SET")
        .map_or_else(|| boats().join("../real-boat-fullres"), PathBuf::from);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|p| !["md", "json"].contains(&p.extension().unwrap().to_str().unwrap()))
        .collect();
    files.sort();
    let mut project = unaligned(1);
    let photo = project.images.remove(0);
    for (id, path) in (0..).zip(files) {
        let mut photo = photo.clone();
        photo.id = id;
        photo.image.path = path;
        photo.image.content_hash = None;
        project.images.push(photo);
    }
    project
}

#[test]
fn a_run_reports_its_steps_and_stops_soon_after_a_cancel() {
    let project = slow_set();
    let photos = project.images.len();
    let run = |cancel_after: Option<Duration>| {
        let steps = Arc::new(Mutex::new(Vec::new()));
        let cancel = Arc::new(AtomicBool::new(false));
        let watch = Watch {
            cancel: Some(cancel.clone()),
            progress: Some(Arc::new({
                let steps = steps.clone();
                move |step, done, total| steps.lock().unwrap().push((step, done, total))
            })),
        };
        let mut bench = Bench::new();
        let mut project = project.clone();
        let started = Instant::now();
        let cancelled_at = Arc::new(Mutex::new(None));
        if let Some(wait) = cancel_after {
            let at = cancelled_at.clone();
            let cancel = cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(wait);
                *at.lock().unwrap() = Some(Instant::now());
                cancel.store(true, Ordering::Relaxed);
            });
        }
        let mut at_solve = "";
        let result = bench
            .pipeline
            .match_new_photos(&bench.path, &mut project, &watch)
            .and_then(|matched| {
                bench.pipeline.stitch_preview_of_loaded(
                    &bench.path,
                    &project_enabled_only(&project).0,
                    matched.loaded,
                    BaBackend::InProcess,
                    Some(&cancel),
                    Some(&mut |stage, _| at_solve = stage),
                    None,
                    None,
                )
            });
        let waited = cancelled_at.lock().unwrap().map(|at: Instant| at.elapsed());
        let steps = steps.lock().unwrap().clone();
        eprintln!(
            "{cancel_after:?}: {waited:?} at {at_solve} {:?}",
            steps.last()
        );
        (result.err(), started.elapsed(), waited, steps)
    };

    let (error, whole, _, steps) = run(None);
    assert!(error.is_none(), "{error:?}");
    for step in ["load", "detect"] {
        let counts: Vec<_> = steps.iter().filter(|s| s.0 == step).collect();
        assert_eq!(counts.len(), photos + 1);
        assert!((0..).zip(&counts).all(|(i, s)| (s.1, s.2) == (i, photos)));
    }
    assert!(steps.iter().any(|s| s.0 == "match" && s.1 == s.2));

    for part in 0..10 {
        let (error, _, waited, _) = run(Some(whole * part / 10));
        // A run can be faster than the first one and end before its cancel.
        let Some(error) = error else { continue };
        let info = panobella_diagnostics::diagnose_anyhow(&error, None);
        assert_eq!(info.code, "AS-CANCELLED", "{error:#}");
        // Measured below 0.5 s; the rest is for a busy machine.
        assert!(waited.unwrap() < Duration::from_secs(3), "{waited:?}");
    }
}
