//! Undo participation tests for the editor commands the Panorama Editor drives:
//! rotation/crop/projection writes push undo entries.
//! The view-local renderer gestures never reach the backend at all (no IPC on
//! the pointer path — asserted frontend-side by the PeCanvas instrumented
//! test), so there is no backend surface for them to bypass undo with.

#[cfg(test)]
mod tests {
    use crate::commands::batch::BatchQueueRegistry;
    use crate::jobs;
    use crate::services::launch::{LaunchContext, OpenTargetKind};
    use crate::services::session::blank_project;
    use crate::settings;
    use crate::undo;
    use crate::{AppState, PreviewPathState, SessionState};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    fn test_state() -> AppState {
        AppState {
            legacy: Arc::new(PreviewPathState::default()),
            thumb_cache: Mutex::new(crate::services::preview::ThumbCache::default()),
            settings: Arc::new(Mutex::new(settings::UserSettingsV1::default())),
            session: Arc::new(Mutex::new(SessionState {
                project_path: None,
                project: blank_project(),
                editor_preview_mode: panobella_project::EditorPreviewModeV1::DisplayReferred,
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
            pipeline: Arc::new(Mutex::new(panobella_pipeline::Pipeline::new(
                PathBuf::from(".panobella-editor-undo-test-cache"),
            ))),
            batch_queues: Arc::new(Mutex::new(BatchQueueRegistry::default())),
            artifact_cache: Arc::new(Mutex::new(None)),
            render_extras: Arc::new(Mutex::new(None)),
            gpu_diagnostics: crate::services::pipeline::new_gpu_diagnostics_slot(),
        }
    }

    #[test]
    fn editor_set_rotation_pushes_undo() {
        let state = test_state();
        crate::commands::editor::editor_set_rotation_inner(&state, 12.5, -3.0, 1.0)
            .expect("rotate");
        let session = state.session.lock().unwrap();
        assert!(session.undo.can_undo(), "rotation edit must push undo");
        assert_eq!(session.undo.undo_len(), 1);
        assert!(!session.undo.can_redo());
    }

    #[test]
    fn editor_writes_each_push_undo() {
        let state = test_state();
        crate::commands::editor::editor_set_crop_rect_inner(&state, 10, 10, 100, 80).expect("crop");
        crate::commands::editor::editor_set_projection_inner(&state, "cylindrical".to_string())
            .expect("projection");
        crate::commands::editor::editor_set_rectilinear_hfov_inner(&state, 100.0).expect("hfov");
        crate::commands::editor::editor_set_projection_compression_inner(
            &state,
            "cylindrical".to_string(),
            0.5,
        )
        .expect("compression");
        let session = state.session.lock().unwrap();
        assert_eq!(
            session.undo.undo_len(),
            4,
            "each editor write must push its own undo entry"
        );
    }

    #[test]
    fn editor_get_render_extras_starts_empty_and_reads_snapshot() {
        let state = test_state();
        let empty = crate::commands::editor::editor_get_render_extras_inner(&state).expect("read");
        assert!(empty.is_none(), "extras are empty before the first preview");
        publish_extras(&state);
        let snapshot =
            crate::commands::editor::editor_get_render_extras_inner(&state).expect("read");
        let snapshot = snapshot.expect("populated after publish");
        assert_eq!(snapshot.gains.get("3"), Some(&[1.1, 0.9, 1.0]));
        assert_eq!(snapshot.seam.unwrap().labels, [3, 3]);
    }

    /// What a preview of the current session project would publish.
    fn publish_extras(state: &AppState) {
        use crate::services::preview::{render_extras_keys, session_project_path};
        let session = state.session.lock().unwrap();
        *state.render_extras.lock().unwrap() = Some(crate::RenderExtrasSnapshot {
            gains: [("3".to_string(), [1.1, 0.9, 1.0])].into_iter().collect(),
            seam: Some(crate::SeamLabelMapSnapshot {
                width: 2,
                height: 1,
                labels: vec![3, 3],
            }),
            keys: render_extras_keys(&session_project_path(&session), &session.project),
        });
    }

    /// The solved gains and seam of one project state must not be drawn over
    /// another, and an edit that leaves them valid must not take them away.
    #[test]
    fn render_extras_follow_the_project_they_were_solved_for() {
        type Edit = fn(&mut panobella_project::PanobellaProjectV1);
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("a.png");
        std::fs::write(&image, b"one").unwrap();
        let state = test_state();
        let mut project: panobella_project::PanobellaProjectV1 =
            serde_json::from_value(serde_json::json!({
                "version": 1,
                "images": [{"id": 3, "image": {"path": image}}],
            }))
            .unwrap();
        project.photometric = blank_project().photometric;
        state.session.lock().unwrap().project = project.clone();
        let read = || {
            let extras = crate::commands::editor::editor_get_render_extras_inner(&state).unwrap();
            (extras.is_some(), extras.is_some_and(|e| e.seam.is_some()))
        };
        let edits: [(&str, Edit, (bool, bool)); 10] = [
            ("nothing", |_| {}, (true, true)),
            (
                "recorded hash",
                |p| p.images[0].image.content_hash = Some("h".into()),
                (true, true),
            ),
            (
                "output quality",
                |p| p.output.format = "tiff".into(),
                (true, true),
            ),
            ("rotation", |p| p.editor.global_yaw_deg = 9.0, (true, false)),
            ("seam", |p| p.photometric.seam = "off".into(), (true, false)),
            (
                "tone mapping",
                |p| p.photometric.tonemap.exposure += 1.0,
                (true, true),
            ),
            (
                "seam pins",
                |p| {
                    let pins = serde_json::json!({
                        "canvas_width": 2,
                        "canvas_height": 1,
                        "layer": {"path": "pins.png", "content_hash": "h"},
                    });
                    p.seam_constraints = serde_json::from_value(pins).unwrap();
                },
                (true, false),
            ),
            (
                "exposure",
                |p| p.photometric.exposure_comp = "off".into(),
                (false, false),
            ),
            (
                "image gain",
                |p| p.images[0].exposure_gain_rgb = Some([2.0; 3]),
                (false, false),
            ),
            ("other project", |p| *p = blank_project(), (false, false)),
        ];
        for (name, edit, expected) in edits {
            state.session.lock().unwrap().project = project.clone();
            publish_extras(&state);
            edit(&mut state.session.lock().unwrap().project);
            assert_eq!(read(), expected, "{name}");
        }
        state.session.lock().unwrap().project = project.clone();
        publish_extras(&state);
        std::fs::write(&image, b"longer").unwrap();
        assert_eq!(read(), (false, false), "image edited in place");
    }
}
