//! Launch/open-target resolution shared by the startup glue (app_runtime)
//! and the app-session commands: command-line parsing, open-path
//! classification, and multi-window session spawning.

use serde::Serialize;

use crate::services::session::blank_project;
use crate::undo;
use crate::{settings, SessionState};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OpenTargetKind {
    None,
    Project,
    Viewer,
    BatchList,
    Unsupported,
}
impl From<settings::RecentFileKindV1> for OpenTargetKind {
    fn from(value: settings::RecentFileKindV1) -> Self {
        match value {
            settings::RecentFileKindV1::Project => Self::Project,
            settings::RecentFileKindV1::Viewer => Self::Viewer,
            settings::RecentFileKindV1::BatchList => Self::BatchList,
        }
    }
}
impl From<OpenTargetKind> for settings::RecentFileKindV1 {
    fn from(value: OpenTargetKind) -> Self {
        match value {
            OpenTargetKind::Project => Self::Project,
            OpenTargetKind::Viewer => Self::Viewer,
            OpenTargetKind::BatchList => Self::BatchList,
            OpenTargetKind::None | OpenTargetKind::Unsupported => Self::Project,
        }
    }
}
#[derive(Debug, Clone)]
pub(crate) struct ResolvedOpenTarget {
    pub(crate) path: PathBuf,
    pub(crate) kind: OpenTargetKind,
}
#[derive(Debug, Clone, Serialize)]
pub(crate) struct LaunchContext {
    pub(crate) kind: OpenTargetKind,
    pub(crate) path: Option<String>,
    pub(crate) message: Option<String>,
    pub(crate) restored_session: bool,
}
#[derive(Debug, Default)]
pub(crate) struct ParsedLaunchArgs {
    pub(crate) target: Option<PathBuf>,
    pub(crate) force_viewer: bool,
    pub(crate) disable_session_restore: bool,
}
pub(crate) fn parse_launch_args_from_args<I, S>(args: I) -> ParsedLaunchArgs
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString>,
{
    let mut parsed = ParsedLaunchArgs::default();
    let mut pending_viewer_value = false;
    for arg in args.into_iter().skip(1) {
        let arg = arg.into();
        let arg_text = arg.to_string_lossy();

        if pending_viewer_value {
            parsed.target = Some(PathBuf::from(arg));
            parsed.force_viewer = true;
            pending_viewer_value = false;
            continue;
        }

        if arg_text == "--viewer" {
            pending_viewer_value = true;
            continue;
        }

        if let Some(rest) = arg_text.strip_prefix("--viewer=") {
            if !rest.is_empty() {
                parsed.target = Some(PathBuf::from(rest));
                parsed.force_viewer = true;
            }
            continue;
        }

        if arg_text == "--no-session-restore" {
            parsed.disable_session_restore = true;
            continue;
        }

        if arg_text == "--" {
            continue;
        }

        if arg_text.starts_with('-') {
            continue;
        }

        if parsed.target.is_none() {
            parsed.target = Some(PathBuf::from(arg));
        }
    }

    parsed
}
/// Raster extensions the `image` crate decodes natively — the floor of what
/// source-image classification accepts.
const RASTER_IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "tif", "tiff"];

/// Whether a (lowercased) extension names a supported source image: the
/// native raster list plus platform HEIF and every RAW extension core's decoder accepts
/// (`panobella_core::raw::RawProcessor::is_raw_extension`; core keeps the
/// RAW_EXTENSIONS const private, so classification defers to its predicate —
/// .dng/.cr3/.nef/... must not be dropped as "unsupported" before core ever
/// sees them).
pub(crate) fn is_image_extension(ext: &str) -> bool {
    RASTER_IMAGE_EXTENSIONS.contains(&ext)
        || panobella_core::input::is_heif_extension(ext)
        || panobella_core::raw::RawProcessor::is_raw_extension(ext)
}
pub(crate) fn path_extension_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
}
pub(crate) fn path_file_name_lower(path: &Path) -> Option<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_ascii_lowercase())
}
pub(crate) fn path_looks_like_viewer_bundle_dir(path: &Path) -> bool {
    path.is_dir() && (path.join("tour.json").is_file() || path.join("config.json").is_file())
}
pub(crate) fn read_json_value(path: &Path) -> Option<serde_json::Value> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}
pub(crate) fn json_looks_like_viewer_tour(value: &serde_json::Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if obj.get("version").and_then(|value| value.as_u64()) != Some(1) {
        return false;
    }
    obj.get("scenes")
        .and_then(|value| value.as_array())
        .is_some_and(|scenes| {
            scenes.iter().any(|scene| {
                let Some(scene_obj) = scene.as_object() else {
                    return false;
                };
                scene_obj
                    .get("id")
                    .and_then(|value| value.as_str())
                    .is_some()
                    && scene_obj
                        .get("config")
                        .and_then(|value| value.as_str())
                        .is_some()
            })
        })
}
pub(crate) fn json_looks_like_viewer_scene(value: &serde_json::Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    let version = obj.get("version").and_then(|value| value.as_u64());
    if !matches!(version, Some(1 | 2)) {
        return false;
    }
    obj.get("deep_zoom_manifest").is_some()
        || obj
            .get("assets")
            .and_then(|value| value.as_object())
            .is_some_and(|assets| assets.contains_key("equirect") || assets.contains_key("cubemap"))
        || obj.get("mode").and_then(|value| value.as_str()).is_some()
}
pub(crate) fn json_looks_like_deepzoom_manifest(value: &serde_json::Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    obj.get("version").and_then(|value| value.as_u64()) == Some(1)
        && obj.get("layout").and_then(|value| value.as_str()) == Some("aurastitch-deepzoom-v1")
        && obj.get("width").and_then(|value| value.as_u64()).is_some()
        && obj.get("height").and_then(|value| value.as_u64()).is_some()
}
pub(crate) fn path_looks_like_viewer_json(path: &Path) -> bool {
    path.is_file()
        && read_json_value(path).is_some_and(|value| {
            json_looks_like_viewer_tour(&value)
                || json_looks_like_viewer_scene(&value)
                || json_looks_like_deepzoom_manifest(&value)
        })
}
pub(crate) fn classify_open_path(path: &Path, force_viewer: bool) -> OpenTargetKind {
    if force_viewer {
        return OpenTargetKind::Viewer;
    }
    if path_looks_like_viewer_bundle_dir(path) {
        return OpenTargetKind::Viewer;
    }
    let Some(file_name) = path_file_name_lower(path) else {
        return OpenTargetKind::Unsupported;
    };
    let ext = path_extension_lower(path);

    if ext.as_deref().is_some_and(is_image_extension) {
        return OpenTargetKind::Viewer;
    }
    // The `.aurastitch*` endings are the old name's and stay readable (ADR-0066).
    if [
        ".panobella-project",
        ".panobella",
        ".aurastitch-project",
        ".aurastitch",
    ]
    .iter()
    .any(|ending| file_name.ends_with(ending))
    {
        return OpenTargetKind::Project;
    }
    if [".panobella-batch", ".aurastitch-batch", ".batch.json"]
        .iter()
        .any(|ending| file_name.ends_with(ending))
    {
        return OpenTargetKind::BatchList;
    }

    if ext.as_deref() == Some("json") {
        if let Ok(bytes) = std::fs::read(path) {
            if serde_json::from_slice::<panobella_project::PanobellaProjectV1>(&bytes).is_ok() {
                return OpenTargetKind::Project;
            }
            if serde_json::from_slice::<panobella_batch::BatchState>(&bytes).is_ok() {
                return OpenTargetKind::BatchList;
            }
        }
    }

    if path_looks_like_viewer_json(path) {
        return OpenTargetKind::Viewer;
    }

    OpenTargetKind::Unsupported
}
pub(crate) fn sanitize_session_restore_targets(
    windows: &[settings::SessionWindowEntryV1],
) -> Vec<ResolvedOpenTarget> {
    let mut out = Vec::new();
    for window in windows {
        let path_is_supported = match window.kind {
            settings::RecentFileKindV1::Project | settings::RecentFileKindV1::BatchList => {
                window.path.is_file()
            }
            settings::RecentFileKindV1::Viewer => window.path.is_file() || window.path.is_dir(),
        };
        if !path_is_supported {
            continue;
        }
        out.push(ResolvedOpenTarget {
            path: window.path.clone(),
            kind: window.kind.into(),
        });
    }
    out
}
pub(crate) fn spawn_args_for_target(target: &ResolvedOpenTarget) -> Vec<OsString> {
    let mut args = vec![OsString::from("--no-session-restore")];
    if target.kind == OpenTargetKind::Viewer {
        args.push(OsString::from("--viewer"));
    }
    args.push(target.path.as_os_str().to_os_string());
    args
}
pub(crate) fn spawn_additional_instance_for_target(
    target: &ResolvedOpenTarget,
) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = std::process::Command::new(exe)
        .args(spawn_args_for_target(target))
        .spawn()
        .map_err(|e| {
            format!(
                "failed to spawn new window for {}: {e}",
                target.path.display()
            )
        })?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
/// The endings File > Open offers (`PROJECT_FILTER` in `lib/paths.ts`) and the
/// bundle registers. `.aurastitch*` are the old name's (ADR-0066).
#[cfg(any(target_os = "macos", test))]
fn has_project_ending(path: &Path) -> bool {
    matches!(
        path_extension_lower(path).as_deref(),
        Some("panobella" | "panobella-project" | "aurastitch" | "aurastitch-project" | "json")
    )
}

/// What Finder handed over (`RunEvent::Opened`), kept until the window asks
/// for it. Only macOS sends that event.
#[derive(Default)]
pub(crate) struct OpenedFiles {
    pending: std::sync::Mutex<Option<PathBuf>>,
    viewer_window: std::sync::atomic::AtomicBool,
}

/// What [`OpenedFiles::receive`] leaves for the event loop to do.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum OpenedAction {
    Ignore,
    TellWindow,
    /// This window is a viewer and cannot show a project.
    NewWindow(PathBuf),
}

impl OpenedFiles {
    /// Keep the first project among `paths`; the endings are those of File >
    /// Open.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn receive(&self, paths: impl IntoIterator<Item = PathBuf>) -> OpenedAction {
        let Some(path) = paths.into_iter().find(|path| has_project_ending(path)) else {
            return OpenedAction::Ignore;
        };
        if self.viewer_window.load(std::sync::atomic::Ordering::SeqCst) {
            return OpenedAction::NewWindow(path);
        }
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
        OpenedAction::TellWindow
    }

    pub(crate) fn take(&self) -> Option<PathBuf> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// The context the window starts with. An opened file comes before the
    /// restored session.
    pub(crate) fn launch_context(&self, launch: &LaunchContext) -> LaunchContext {
        let mut context = launch.clone();
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if context.restored_session && pending.is_some() {
            context = LaunchContext {
                kind: OpenTargetKind::None,
                path: None,
                message: None,
                restored_session: false,
            };
        }
        self.viewer_window.store(
            context.kind == OpenTargetKind::Viewer,
            std::sync::atomic::Ordering::SeqCst,
        );
        context
    }
}

pub(crate) fn build_launch_context(
    settings: &settings::UserSettingsV1,
    runtime_active: bool,
    args: &ParsedLaunchArgs,
) -> (
    LaunchContext,
    Option<ResolvedOpenTarget>,
    Vec<ResolvedOpenTarget>,
) {
    if let Some(path) = args.target.as_ref() {
        let kind = classify_open_path(path, args.force_viewer);
        let target = ResolvedOpenTarget {
            path: path.clone(),
            kind,
        };
        if kind == OpenTargetKind::Unsupported {
            return (
                LaunchContext {
                    kind,
                    path: Some(path.display().to_string()),
                    message: Some(format!(
                        "Panobella does not recognize '{}' as a project, panorama, or batch queue.",
                        path.display()
                    )),
                    restored_session: false,
                },
                None,
                Vec::new(),
            );
        }
        return (
            LaunchContext {
                kind,
                path: Some(path.display().to_string()),
                message: None,
                restored_session: false,
            },
            Some(target),
            Vec::new(),
        );
    }

    if !args.disable_session_restore && settings.restore_last_session && !runtime_active {
        let mut restored = sanitize_session_restore_targets(&settings.last_session.windows);
        if let Some(primary) = restored.first().cloned() {
            let extras = if restored.len() > 1 {
                restored.split_off(1)
            } else {
                Vec::new()
            };
            return (
                LaunchContext {
                    kind: primary.kind,
                    path: Some(primary.path.display().to_string()),
                    message: None,
                    restored_session: true,
                },
                Some(primary),
                extras,
            );
        }
    }

    (
        LaunchContext {
            kind: OpenTargetKind::None,
            path: None,
            message: None,
            restored_session: false,
        },
        None,
        Vec::new(),
    )
}
pub(crate) fn initial_session_from_launch(
    settings: &settings::UserSettingsV1,
    primary_target: Option<&ResolvedOpenTarget>,
    launch_args: &ParsedLaunchArgs,
) -> SessionState {
    let mut session = SessionState {
        project_path: None,
        project: blank_project(),
        editor_preview_mode: panobella_project::EditorPreviewModeV1::DisplayReferred,
        dirty: false,
        undo: undo::UndoStack::default(),
        last_autosave_at: None,
        last_autosave_bytes: None,
    };
    let load_into_session = |session: &mut SessionState, path: &std::path::Path| -> bool {
        if let Ok(mut proj) = panobella_project::PanobellaProjectV1::load_json(path) {
            crate::services::project_sanitize::normalize_photometric_seam_state(&mut proj);
            // Resolve CLI-relative image paths against the
            // project dir so previews/thumbnails read the right files.
            if let Some(project_dir) = path.parent() {
                crate::services::project_sanitize::absolutize_image_paths(&mut proj, project_dir);
            }
            let preview_mode = proj.editor_ui.post_process.preview_mode;
            session.project_path = Some(path.to_path_buf());
            session.project = proj;
            session.editor_preview_mode = preview_mode;
            session.dirty = false;
            return true;
        }
        false
    };
    if let Some(target) = primary_target.as_ref() {
        if target.kind == OpenTargetKind::Project {
            load_into_session(&mut session, &target.path);
        }
    } else if launch_args.target.is_none()
        && settings.restore_last_session
        && !launch_args.disable_session_restore
    {
        // A deleted/renamed `last_open_project` no longer
        // silently degrades to an empty untitled project — fall back to the
        // most recent *existing* project in the recents list instead.
        let mut candidates: Vec<std::path::PathBuf> = Vec::new();
        if let Some(p) = settings.last_open_project.clone() {
            candidates.push(p);
        }
        for entry in &settings.recent_files {
            if entry.kind == settings::RecentFileKindV1::Project {
                candidates.push(entry.path.clone());
            }
        }
        for candidate in candidates {
            if !candidate.is_file() {
                continue;
            }
            if load_into_session(&mut session, &candidate) {
                break;
            }
        }
    }
    session
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::preview::write_png;
    use crate::services::session::blank_project;
    use crate::settings;
    use proptest::prelude::*;
    use std::ffi::OsString;
    use std::path::PathBuf;
    proptest! {
        #[test]
        fn deepzoom_manifest_classifier_handles_arbitrary_json(input in "[ -~\\n\\r\\t]{0,2048}") {
            let value = serde_json::from_str::<serde_json::Value>(&input).unwrap_or(serde_json::Value::Null);
            let is_manifest = json_looks_like_deepzoom_manifest(&value);
            if is_manifest {
                prop_assert_eq!(value.get("layout").and_then(|v| v.as_str()), Some("aurastitch-deepzoom-v1"));
                prop_assert!(value.get("width").and_then(|v| v.as_u64()).is_some());
                prop_assert!(value.get("height").and_then(|v| v.as_u64()).is_some());
            }
        }
    }
    #[test]
    fn parse_launch_args_supports_explicit_viewer_flag() {
        let args = vec!["panobella", "--viewer", "/tmp/pano.jpg"];
        let parsed = parse_launch_args_from_args(args);
        assert_eq!(parsed.target, Some(PathBuf::from("/tmp/pano.jpg")));
        assert!(parsed.force_viewer);
    }
    /// Source-image classification must admit every RAW extension core's
    /// decoder accepts (the "app rejects .dng" gap): the drop/open plan and
    /// the launch classifier defer to `RawProcessor::is_raw_extension`.
    #[test]
    fn is_image_extension_accepts_raw_and_raster_exts() {
        for ext in ["jpg", "jpeg", "png", "tif", "tiff"] {
            assert!(is_image_extension(ext), "raster ext {ext} must classify");
        }
        for ext in ["heic", "heif"] {
            assert_eq!(is_image_extension(ext), cfg!(target_os = "macos"));
        }
        for ext in [
            "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "x3f",
        ] {
            assert!(
                is_image_extension(ext),
                "RAW ext {ext} must classify (core raw.rs accepts it)"
            );
            assert!(
                panobella_core::raw::RawProcessor::is_raw_extension(ext),
                "cross-check: {ext} must stay a core RAW extension"
            );
        }
        for ext in ["exe", "json", "mov", "batch", "panobella", "txt"] {
            assert!(
                !is_image_extension(ext),
                "non-image ext {ext} must not classify"
            );
        }
    }
    #[test]
    fn parse_launch_args_supports_equals_syntax() {
        let args = vec!["panobella", "--viewer=/tmp/pano.jpg"];
        let parsed = parse_launch_args_from_args(args);
        assert_eq!(parsed.target, Some(PathBuf::from("/tmp/pano.jpg")));
        assert!(parsed.force_viewer);
    }
    #[test]
    fn parse_launch_args_fall_back_to_first_positional_arg() {
        let args = vec!["panobella", "--verbose", "relative/pano.tif"];
        let parsed = parse_launch_args_from_args(args);
        assert_eq!(parsed.target, Some(PathBuf::from("relative/pano.tif")));
        assert!(!parsed.force_viewer);
    }
    #[test]
    fn parse_launch_args_tracks_session_restore_flag() {
        let args = vec!["panobella", "--no-session-restore"];
        let parsed = parse_launch_args_from_args(args);
        assert!(parsed.target.is_none());
        assert!(parsed.disable_session_restore);
    }
    #[test]
    fn classify_open_path_distinguishes_project_batch_and_viewer() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("project.json");
        blank_project().save_json(&project_path).unwrap();
        let batch_path = dir.path().join("batch_state.json");
        panobella_batch::save_state_atomic(
            &batch_path,
            &panobella_batch::BatchState::new(vec![panobella_batch::BatchJob {
                id: "job-1".to_string(),
                name: "job-1".to_string(),
                project_path: project_path.clone(),
                output_dir: dir.path().join("out"),
                template_path: None,
                inputs: Vec::new(),
                output_name: None,
                format: None,
                run_align_before: None,
                delete_project_after: None,
            }]),
        )
        .unwrap();
        let viewer_path = dir.path().join("pano.jpg");
        write_png(&viewer_path, 8, 4, [0, 0, 255, 255]);
        assert_eq!(
            classify_open_path(&project_path, false),
            OpenTargetKind::Project
        );
        assert_eq!(
            classify_open_path(&batch_path, false),
            OpenTargetKind::BatchList
        );
        assert_eq!(
            classify_open_path(&viewer_path, false),
            OpenTargetKind::Viewer
        );
    }
    #[test]
    fn classify_open_path_accepts_viewer_bundle_dirs_and_json_manifests() {
        let dir = tempfile::tempdir().unwrap();
        let bundle_dir = dir.path().join("viewer-bundle");
        std::fs::create_dir_all(&bundle_dir).unwrap();
        std::fs::write(
            bundle_dir.join("tour.json"),
            serde_json::json!({
                "version": 1,
                "initial_scene": "scene-1",
                "scenes": [{ "id": "scene-1", "config": "config.json" }]
            })
            .to_string(),
        )
        .unwrap();
        let manifest_path = dir.path().join("harbor.viewer.json");
        std::fs::write(
            &manifest_path,
            serde_json::json!({
                "version": 2,
                "mode": "equirect",
                "width": 8000,
                "height": 4000,
                "assets": { "equirect": "panorama.jpg" },
                "scene": { "id": "scene", "title": "Harbor" }
            })
            .to_string(),
        )
        .unwrap();
        let deepzoom_path = dir.path().join("manifest.json");
        std::fs::write(
            &deepzoom_path,
            serde_json::json!({
                "version": 1,
                "layout": "aurastitch-deepzoom-v1",
                "width": 12000,
                "height": 6000
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            classify_open_path(&bundle_dir, false),
            OpenTargetKind::Viewer
        );
        assert_eq!(
            classify_open_path(&manifest_path, false),
            OpenTargetKind::Viewer
        );
        assert_eq!(
            classify_open_path(&deepzoom_path, false),
            OpenTargetKind::Viewer
        );
    }
    #[test]
    fn no_project_comes_back_with_session_restore_off() {
        let tmp = tempfile::tempdir().unwrap();
        let project_path = tmp.path().join("last.panobella.json");
        blank_project().save_json(&project_path).unwrap();
        let mut settings = settings::UserSettingsV1 {
            last_open_project: Some(project_path.clone()),
            ..Default::default()
        };
        settings.push_recent_file(&project_path, settings::RecentFileKindV1::Project);
        let args = ParsedLaunchArgs::default();

        settings.restore_last_session = false;
        let session = initial_session_from_launch(&settings, None, &args);
        assert_eq!(session.project_path, None);

        settings.restore_last_session = true;
        let session = initial_session_from_launch(&settings, None, &args);
        assert_eq!(session.project_path, Some(project_path));
    }

    #[test]
    fn build_launch_context_restores_last_session_when_idle() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("project.json");
        blank_project().save_json(&project_path).unwrap();
        let viewer_path = dir.path().join("pano.jpg");
        write_png(&viewer_path, 8, 4, [255, 255, 0, 255]);
        let mut settings = settings::UserSettingsV1::default();
        settings.set_last_session_windows([
            settings::SessionWindowEntryV1 {
                path: project_path.clone(),
                kind: settings::RecentFileKindV1::Project,
            },
            settings::SessionWindowEntryV1 {
                path: viewer_path.clone(),
                kind: settings::RecentFileKindV1::Viewer,
            },
        ]);
        let (ctx, primary, extras) =
            build_launch_context(&settings, false, &ParsedLaunchArgs::default());
        assert!(ctx.restored_session);
        assert_eq!(ctx.kind, OpenTargetKind::Project);
        assert_eq!(primary.unwrap().path, project_path);
        assert_eq!(extras.len(), 1);
        assert_eq!(extras[0].kind, OpenTargetKind::Viewer);
    }
    #[test]
    fn build_launch_context_restores_viewer_bundle_dirs_when_idle() {
        let dir = tempfile::tempdir().unwrap();
        let bundle_dir = dir.path().join("viewer-bundle");
        std::fs::create_dir_all(&bundle_dir).unwrap();
        std::fs::write(bundle_dir.join("config.json"), "{}\n").unwrap();
        let mut settings = settings::UserSettingsV1::default();
        settings.set_last_session_windows([settings::SessionWindowEntryV1 {
            path: bundle_dir.clone(),
            kind: settings::RecentFileKindV1::Viewer,
        }]);
        let (ctx, primary, extras) =
            build_launch_context(&settings, false, &ParsedLaunchArgs::default());
        assert!(ctx.restored_session);
        assert_eq!(ctx.kind, OpenTargetKind::Viewer);
        assert_eq!(primary.unwrap().path, bundle_dir);
        assert!(extras.is_empty());
    }
    #[test]
    fn build_launch_context_does_not_restore_when_runtime_active() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("project.json");
        blank_project().save_json(&project_path).unwrap();
        let mut settings = settings::UserSettingsV1::default();
        settings.set_last_session_windows([settings::SessionWindowEntryV1 {
            path: project_path,
            kind: settings::RecentFileKindV1::Project,
        }]);
        let (ctx, primary, extras) =
            build_launch_context(&settings, true, &ParsedLaunchArgs::default());
        assert_eq!(ctx.kind, OpenTargetKind::None);
        assert!(primary.is_none());
        assert!(extras.is_empty());
    }
    #[test]
    fn spawn_args_include_viewer_flag_only_for_viewer_targets() {
        let viewer = ResolvedOpenTarget {
            path: PathBuf::from("/tmp/pano.jpg"),
            kind: OpenTargetKind::Viewer,
        };
        let project = ResolvedOpenTarget {
            path: PathBuf::from("/tmp/project.json"),
            kind: OpenTargetKind::Project,
        };
        let viewer_args = spawn_args_for_target(&viewer);
        let project_args = spawn_args_for_target(&project);
        assert_eq!(
            viewer_args,
            vec![
                OsString::from("--no-session-restore"),
                OsString::from("--viewer"),
                OsString::from("/tmp/pano.jpg"),
            ]
        );
        assert_eq!(
            project_args,
            vec![
                OsString::from("--no-session-restore"),
                OsString::from("/tmp/project.json"),
            ]
        );
    }

    #[test]
    fn opened_project_waits_and_comes_before_the_restored_session() {
        let opened = OpenedFiles::default();
        let restored = LaunchContext {
            kind: OpenTargetKind::Viewer,
            path: Some("/p/pano.jpg".into()),
            message: None,
            restored_session: true,
        };
        assert_eq!(
            opened.receive([PathBuf::from("/p/pano.jpg")]),
            OpenedAction::Ignore
        );
        assert_eq!(
            opened.receive([PathBuf::from("/p/a.aurastitch.JSON")]),
            OpenedAction::TellWindow
        );
        assert_eq!(opened.launch_context(&restored).kind, OpenTargetKind::None);
        assert_eq!(opened.take(), Some(PathBuf::from("/p/a.aurastitch.JSON")));
        assert_eq!(opened.take(), None);

        // A window that shows a viewer passes the project on.
        assert_eq!(
            opened.launch_context(&restored).kind,
            OpenTargetKind::Viewer
        );
        let project = PathBuf::from("/p/b.panobella");
        assert_eq!(
            opened.receive([project.clone()]),
            OpenedAction::NewWindow(project)
        );
    }
}
