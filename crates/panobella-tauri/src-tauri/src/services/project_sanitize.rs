//! Load-boundary project sanitizers (UX review).
//!
//! Projects enter the session from three places: the boot auto-open
//! (`services::launch::initial_session_from_launch`), `project_open`, and
//! `project_restore_autosave`. Every entry point runs these normalizers so a
//! project file written by an interrupted session cannot carry an internally
//! inconsistent combination into the running app.
//!
//! This deliberately lives in the src-tauri layer, not `panobella-project`:
//! the schema crate accepts the state (it is individually valid), while the
//! app layer owns the UX contract that `photometric.seam = "on"` implies the
//! optimum seam finder the constraint painter requires.

use panobella_project::PanobellaProjectV1;
use std::path::Path;

/// Absolutize source-image paths against the project directory (relative ones
/// only). CLI-written projects store image paths relative to the project file
/// (`panobella-cli align` does this by design), and the engine resolves them
/// against the project dir — but the desktop's preview seam resolves paths
/// against the process CWD, so a project opened in the desktop showed blank
/// thumbnails and empty dimensions with no error whenever the launch directory
/// differed from the project directory.
///
/// Runs at every desktop load entry point (see the module docs). Absolute
/// paths pass through unchanged; missing files are left as-is so the engine
/// reports them at render time with its own project-dir-relative fallback.
/// Note: the session holds the absolutized paths, so a subsequent save
/// persists absolute paths — still correct, just no longer relocatable.
///
/// Returns true when any path changed. Idempotent.
pub(crate) fn absolutize_image_paths(project: &mut PanobellaProjectV1, project_dir: &Path) -> bool {
    let mut changed = false;
    for image in &mut project.images {
        if image.image.path.is_relative() {
            image.image.path = project_dir.join(&image.image.path);
            changed = true;
        }
    }
    changed
}

/// Normalize the photometric seam combination the PE "Enable seam finding"
/// button used to write (`seam: "on"` while `seam_mode` stays `"simple"`).
///
/// Semantics per the seam tool contract (`PeSeamSection` /
/// `evaluateSeamToolGuard`): seam finding enabled from the Seam section
/// implies the optimum finder — the simple finder ignores constraint pins, so
/// `on`+`simple` is exactly the state the guard banner then dead-ends on. The
/// on/off toggle is not reachable from the Exposure Seam Placement panel, so
/// `on`+`simple` can only originate from that button (or a hand-edited file);
/// upgrading `seam_mode` to `"graphcut"` preserves the enabled intent instead
/// of silently switching seam finding back off. Plugin seam modes
/// (`seam:*`) and `seam: "off"` states are left untouched.
///
/// Returns true when the project was modified. Idempotent.
pub(crate) fn normalize_photometric_seam_state(project: &mut PanobellaProjectV1) -> bool {
    if project.photometric.seam == "on" && project.photometric.seam_mode == "simple" {
        project.photometric.seam_mode = "graphcut".to_string();
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal v1 project JSON shaped like the poisoned autosave from the UX
    /// review (`photometric.seam: "on"`, `seam_mode: "simple"`; every other
    /// field rides the schema defaults). Embedded so the test runs anywhere
    /// and does not depend on the fixture still existing on this machine.
    const POISONED_JSON: &str = r#"{
        "version": 1,
        "images": [],
        "photometric": { "seam": "on", "seam_mode": "simple" }
    }"#;

    fn write_temp_project(dir: &tempfile::TempDir, json: &str) -> std::path::PathBuf {
        let path = dir.path().join("project.json.autosave.json");
        std::fs::write(&path, json).unwrap();
        path
    }

    /// The regression: the poisoned autosave loads through the same
    /// load-then-normalize path every project entry point uses, and comes out
    /// with seam finding still on but the optimum (graphcut) mode selected —
    /// the state "Enable seam finding" should have produced.
    #[test]
    fn poisoned_autosave_seam_state_is_sanitized_at_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_temp_project(&dir, POISONED_JSON);
        let mut project = PanobellaProjectV1::load_json(&path).unwrap();
        assert_eq!(project.photometric.seam, "on");
        assert_eq!(project.photometric.seam_mode, "simple");

        assert!(normalize_photometric_seam_state(&mut project));
        assert_eq!(project.photometric.seam, "on", "seam finding stays enabled");
        assert_eq!(project.photometric.seam_mode, "graphcut");

        // Idempotent: a second pass is a no-op.
        assert!(!normalize_photometric_seam_state(&mut project));
        assert_eq!(project.photometric.seam_mode, "graphcut");
    }

    /// Consistent states pass through untouched: seam off (the shipped
    /// default keeps `simple`), deliberate optimum mode, and plugin seam
    /// finders.
    #[test]
    fn consistent_seam_states_are_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        for (seam, mode) in [
            ("off", "simple"),
            ("off", "graphcut"),
            ("on", "graphcut"),
            ("on", "seam:custom-plugin-v1"),
        ] {
            let json = format!(
                r#"{{ "version": 1, "images": [], "photometric": {{ "seam": "{seam}", "seam_mode": "{mode}" }} }}"#
            );
            let path = write_temp_project(&dir, &json);
            let mut project = PanobellaProjectV1::load_json(&path).unwrap();
            assert!(
                !normalize_photometric_seam_state(&mut project),
                "seam={seam} mode={mode} must not be rewritten"
            );
            assert_eq!(project.photometric.seam_mode, mode);
        }
    }

    /// Relative image paths resolve against the project
    /// directory (the engine's convention), absolute paths pass through, and
    /// the pass is idempotent.
    #[test]
    fn relative_image_paths_are_absolutized_against_project_dir() {
        let dir = tempfile::tempdir().unwrap();
        let json = r#"{
            "version": 1,
            "images": [
                { "id": 0, "image": { "path": "imgs/a.jpg" } },
                { "id": 1, "image": { "path": "../shared/b.png" } },
                { "id": 2, "image": { "path": "/abs/c.tif" } }
            ]
        }"#;
        let path = write_temp_project(&dir, json);
        let project_dir = path.parent().unwrap().to_path_buf();
        let mut project = PanobellaProjectV1::load_json(&path).unwrap();

        assert!(absolutize_image_paths(&mut project, &project_dir));
        assert_eq!(project.images[0].image.path, project_dir.join("imgs/a.jpg"));
        assert_eq!(
            project.images[1].image.path,
            project_dir.join("../shared/b.png")
        );
        assert_eq!(
            project.images[2].image.path,
            std::path::PathBuf::from("/abs/c.tif")
        );

        // Idempotent: a second pass changes nothing.
        assert!(!absolutize_image_paths(&mut project, &project_dir));
    }
}
