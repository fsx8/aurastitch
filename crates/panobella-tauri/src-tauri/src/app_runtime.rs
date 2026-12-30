use std::sync::{Arc, Mutex};

use tauri::menu::{
    AboutMetadata, MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder,
};
use tauri::{Emitter, Manager as _};

/// Opens the main window in the theme of the preferences. The window shows
/// itself once the page is there, so neither a white window nor the wrong theme
/// flashes up. A page that does not load is shown after a moment as well.
fn open_main_window(
    app: &tauri::App,
    theme: Option<crate::settings::ThemePrefV1>,
) -> tauri::Result<()> {
    use crate::settings::ThemePrefV1;
    let Some(config) = app.config().app.windows.first() else {
        return Ok(());
    };
    let theme = match theme {
        Some(ThemePrefV1::Dark) => Some(tauri::Theme::Dark),
        Some(ThemePrefV1::Light) => Some(tauri::Theme::Light),
        Some(ThemePrefV1::System) | None => None,
    };
    let shown = Arc::new(std::sync::Once::new());
    let first = shown.clone();
    let window = tauri::WebviewWindowBuilder::from_config(app.handle(), config)?
        .theme(theme)
        .visible(false)
        .on_page_load(move |window, load| {
            if load.event() == tauri::webview::PageLoadEvent::Finished {
                first.call_once(|| {
                    let _ = window.show();
                });
            }
        })
        .build()?;
    // The colors of `--pt-bg-window` in src/workbench/theme.css.
    let ground = match window.theme() {
        Ok(tauri::Theme::Light) => tauri::window::Color(0xfa, 0xfa, 0xfa, 0xff),
        _ => tauri::window::Color(0x23, 0x23, 0x23, 0xff),
    };
    let _ = window.set_background_color(Some(ground));
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        shown.call_once(|| {
            let _ = window.show();
        });
    });
    Ok(())
}

/// Native application menu. Command-backed
/// items carry a `cmd/` id prefix and are routed to the frontend command
/// system through the `menu://command` event (handled in
/// useAppCommandSystem.ts); predefined roles (quit, copy/paste, minimize, ...)
/// are performed natively by the OS; quit routes through our dirty guard. Accelerators mirror
/// the frontend keymap defaults in src/commands/builtin.ts — on macOS the
/// native menu consumes the key equivalent, so commands do not double-fire.
///
/// The shared menu definition lives in `src/workbench/shell/menuTree.ts` (the
/// browser-mock in-window menu bar renders from it); this builder is its
/// native mirror. Enablement: the native bar always renders items enabled —
/// command-level `isEnabled` gates execute (a disabled command silently
/// no-ops), mirroring desktop menu conventions; the browser-mock bar greys
/// entries instead (MenuBar.tsx).
pub(crate) fn build_app_menu<M: tauri::Manager<tauri::Wry>>(
    app: &M,
    classic: bool,
) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    let item = |id: &str,
                label: &str,
                accelerator: Option<&str>|
     -> tauri::Result<tauri::menu::MenuItem<tauri::Wry>> {
        let mut builder = MenuItemBuilder::with_id(id, label);
        if let Some(accelerator) = accelerator {
            builder = builder.accelerator(accelerator);
        }
        builder.build(app)
    };

    // The predefined macOS items derive their labels from the process name
    // ("panobella-tauri" in dev builds); pin the product name so About /
    // Hide / Quit read "Panobella" in every build. The roles keep their
    // native behaviors (about panel, hide:). Quit must be a custom item:
    // macOS terminate: bypasses Tauri RunEvent::ExitRequested.
    let app_menu = SubmenuBuilder::new(app, "Panobella")
        .about_with_text(
            "About Panobella",
            Some(AboutMetadata {
                name: Some("Panobella".into()),
                ..Default::default()
            }),
        )
        .separator()
        .item(&item(
            "cmd/view.toggle_preferences",
            "Settings…",
            Some("CmdOrCtrl+,"),
        )?)
        .separator()
        .services()
        .separator()
        .hide_with_text("Hide Panobella")
        .hide_others()
        .show_all()
        .separator()
        .item(&item("app/quit", "Quit Panobella", Some("CmdOrCtrl+Q"))?)
        .build()?;

    let open_recent = SubmenuBuilder::new(app, "Open Recent")
        .item(&item("cmd/file.open_recent", "Recent Projects…", None)?)
        .build()?;

    let file_menu = SubmenuBuilder::new(app, "File")
        .item(&item(
            "cmd/project.new",
            "New Project",
            Some("CmdOrCtrl+N"),
        )?)
        .item(&item(
            "cmd/project.open",
            "Open Project…",
            Some("CmdOrCtrl+O"),
        )?)
        .item(&open_recent)
        .item(&item(
            "cmd/project.apply_template",
            "Apply Template…",
            None,
        )?)
        .separator()
        .item(&item(
            "cmd/images.import",
            "Import Images…",
            Some("CmdOrCtrl+I"),
        )?)
        .item(&item("cmd/project.append", "Append Project…", None)?)
        .separator()
        .item(&item("cmd/project.save", "Save", Some("CmdOrCtrl+S"))?)
        .item(&item("cmd/project.save_as", "Save As…", None)?)
        // "Save as Template…" hidden: no project→template backing exists.
        .separator()
        .item(&item(
            "cmd/workflow.create",
            "Export…",
            Some("CmdOrCtrl+Shift+C"),
        )?)
        .item(&item(
            "cmd/file.restore_recovery_point",
            "Restore Recovery Point…",
            None,
        )?)
        .separator()
        .close_window()
        .build()?;

    let edit_menu = SubmenuBuilder::new(app, "Edit")
        .item(&item("cmd/edit.undo", "Undo", Some("CmdOrCtrl+Z"))?)
        .item(&item("cmd/edit.redo", "Redo", Some("Shift+CmdOrCtrl+Z"))?)
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;

    let view_menu = SubmenuBuilder::new(app, "View")
        .item(&item("cmd/view.zoom_in", "Zoom In", Some("CmdOrCtrl+="))?)
        .item(&item("cmd/view.zoom_out", "Zoom Out", Some("CmdOrCtrl+-"))?)
        .item(&item("cmd/view.zoom_fit", "Zoom Fit", None)?)
        .item(&item("cmd/view.zoom_100", "Zoom 100%", None)?)
        .item(&item("cmd/view.zoom_50", "Zoom 50%", None)?)
        .item(&item("cmd/view.zoom_25", "Zoom 25%", None)?)
        .item(&item("cmd/view.zoom_10", "Zoom 10%", None)?)
        .separator()
        .item(&item("cmd/view.previous_image", "Previous Image", None)?)
        .item(&item("cmd/view.next_image", "Next Image", None)?)
        .separator()
        .item(&item(
            "cmd/view.sidebar_toggle",
            "Toggle Sidebar",
            Some("CmdOrCtrl+B"),
        )?)
        .separator()
        .fullscreen()
        .build()?;

    // Native mirror of the menuTree Images menu.
    let select_menu = SubmenuBuilder::new(app, "Select")
        .item(&item("cmd/images.select_all", "All", None)?)
        .item(&item("cmd/images.select_none", "None", None)?)
        .separator()
        .item(&item(
            "cmd/images.select_included",
            "Included Images",
            None,
        )?)
        .item(&item(
            "cmd/images.select_excluded",
            "Excluded Images",
            None,
        )?)
        .build()?;

    let images_menu = SubmenuBuilder::new(app, "Images")
        .item(&item(
            "cmd/images.import",
            "Add Images…",
            Some("CmdOrCtrl+I"),
        )?)
        .item(&item("cmd/images.remove_selected", "Remove", None)?)
        // "Replace…" hidden: no images-replace command exists.
        .item(&item(
            "cmd/images.open_containing_folder",
            "Open Containing Folder",
            None,
        )?)
        .separator()
        .item(&select_menu)
        .separator()
        .item(&item("cmd/images.move_up", "Move Up", None)?)
        .item(&item("cmd/images.move_down", "Move Down", None)?)
        .separator()
        .item(&item(
            "cmd/images.include_selected",
            "Include In Panorama",
            None,
        )?)
        .item(&item(
            "cmd/images.exclude_selected",
            "Exclude From Panorama",
            None,
        )?)
        .item(&item(
            "cmd/images.include_only_selected",
            "Include Only Selected",
            None,
        )?)
        .item(&item(
            "cmd/images.include_all_but_selected",
            "Include All But Selected",
            None,
        )?)
        .item(&item(
            "cmd/images.remove_excluded",
            "Remove Excluded Images",
            None,
        )?)
        .separator()
        .item(&item("cmd/images.sort", "Sort", None)?)
        .item(&item("cmd/images.reverse_order", "Reverse Order", None)?)
        .build()?;

    // Native mirror of the menuTree Control Points menu:
    // the four CP-editor preference toggles (cpEditorPreferences store; the
    // E6 Preferences CP Editor tab binds the same values), Generate CP routed
    // to the existing assistant commands, and Delete All/Worst onto
    // `cp_delete_all` / `cp_delete_worst`.
    let generate_cp_menu = SubmenuBuilder::new(app, "Generate Control Points")
        .item(&item(
            "cmd/cp.generate_selected",
            "in Selected Images",
            None,
        )?)
        .item(&item(
            "cmd/cp.generate_all",
            "in All Overlapping Images",
            None,
        )?)
        .build()?;

    let control_points_menu = SubmenuBuilder::new(app, "Control Points")
        .item(&item("cmd/cp.editor.auto_jump", "Auto Jump", None)?)
        .item(&item(
            "cmd/cp.editor.link_scrollbars",
            "Link Scrollbars",
            None,
        )?)
        .item(&item("cmd/cp.editor.auto_add", "Auto Add", None)?)
        .item(&item("cmd/cp.editor.auto_contrast", "Auto Contrast", None)?)
        .separator()
        .item(&generate_cp_menu)
        .separator()
        .item(&item(
            "cmd/cp.delete_all",
            "Delete All Control Points",
            None,
        )?)
        .item(&item(
            "cmd/cp.delete_worst",
            "Delete Worst Control Point",
            None,
        )?)
        .build()?;

    let project_menu = SubmenuBuilder::new(app, "Project")
        .item(&item(
            "cmd/workflow.align",
            "Align Images",
            Some("CmdOrCtrl+Shift+A"),
        )?)
        .separator()
        // Optimize routes to `optimizer_run` (thin wrapper over the
        // align solve+persist stage); Initialize drops the stored solution.
        .item(&item("cmd/project.optimize", "Optimize", None)?)
        .item(&item(
            "cmd/project.initialize_and_optimize",
            "Initialize and Optimize",
            None,
        )?)
        .item(&item("cmd/project.preview", "Preview", None)?)
        .separator()
        // Create lands the Create panel (format-audited dropdown) and
        // the send-to-batch flows go live.
        .item(&item(
            "cmd/project.create_panorama",
            "Create Panorama…",
            None,
        )?)
        .item(&item(
            "cmd/project.save_and_send_to_batch_stitcher",
            "Save and Send to Batch Stitcher",
            None,
        )?)
        .item(&item(
            "cmd/project.send_temporary_copy",
            "Send Temporary Copy to Batch Stitcher",
            None,
        )?)
        .build()?;

    let open_folder_menu = SubmenuBuilder::new(app, "Open Folder")
        .item(&item(
            "cmd/tools.open_project_folder",
            "Project Folder",
            None,
        )?)
        .item(&item(
            "cmd/tools.open_output_folder",
            "Output Folder",
            None,
        )?)
        .build()?;

    let panobella_menu = SubmenuBuilder::new(app, "Panobella")
        .item(&item(
            "cmd/app.command_palette",
            "Command Palette…",
            Some("CmdOrCtrl+K"),
        )?)
        .item(&item(
            "cmd/app.keyboard_shortcuts",
            "Keyboard Shortcuts…",
            None,
        )?)
        .separator()
        .item(&item("cmd/tools.recipes", "Recipes…", None)?)
        .separator()
        .item(&item("cmd/tools.job_history", "Job History", None)?)
        .item(&item("cmd/tools.diagnostics", "Diagnostics", None)?)
        .item(&item("cmd/tools.external_tools", "External Tools", None)?)
        .item(&item("cmd/tools.hooks", "Hooks", None)?)
        .item(&item(
            "cmd/tools.plugins_adapters",
            "Plugins && Adapters",
            None,
        )?)
        .item(&item("cmd/tools.cache", "Cache", None)?)
        .item(&item(
            "cmd/tools.fix_output_metadata",
            "Fix Output Metadata",
            None,
        )?)
        .build()?;

    let tools_menu = SubmenuBuilder::new(app, "Tools")
        .item(&open_folder_menu)
        .separator()
        .item(&item("cmd/windows.main_window", "Main Window", None)?)
        .item(&item(
            "cmd/windows.panorama_editor",
            "Panorama Editor",
            None,
        )?)
        .item(&item("cmd/windows.detail_viewer", "Detail Viewer", None)?)
        .item(&item(
            "cmd/view.control_points_table",
            "Control Points Table",
            None,
        )?)
        // Routes to the CP assistant surface (Project Assistant
        // step-2 report; analyze/regenerate commands).
        .item(&item(
            "cmd/tools.control_point_assistant",
            "Control Point Assistant",
            None,
        )?)
        .separator()
        // The Batch Stitcher main-window content surface and
        // the Camera Database dialog are live.
        .item(&item("cmd/view.batch_stitcher", "Batch Stitcher", None)?)
        .item(&item("cmd/tools.batch_builder", "Batch Builder…", None)?)
        .separator()
        .item(&item(
            "cmd/tools.numerical_transform",
            "Numerical Transform",
            None,
        )?)
        .separator()
        .item(&item("cmd/lens.database_dialog", "Lens Database", None)?)
        .item(&item("cmd/tools.camera_database", "Camera Database", None)?)
        .separator()
        .item(&panobella_menu)
        .separator()
        .item(&item(
            "cmd/view.toggle_preferences",
            "Preferences…",
            Some("CmdOrCtrl+,"),
        )?)
        .build()?;

    let window_menu = SubmenuBuilder::new(app, "Window")
        .minimize()
        .maximize()
        .build()?;

    let help_for_tab = MenuItemBuilder::with_id("help.for_tab", "Help for this window")
        .accelerator("F1")
        .build(app)?;
    let help_menu = SubmenuBuilder::new(app, "Help")
        .item(&help_for_tab)
        .item(&item("cmd/tools.about", "About Panobella", None)?)
        .build()?;

    if classic {
        return MenuBuilder::new(app)
            .items(&[
                &app_menu,
                &file_menu,
                &edit_menu,
                &view_menu,
                &images_menu,
                &control_points_menu,
                &project_menu,
                &tools_menu,
                &window_menu,
                &help_menu,
            ])
            .build();
    }

    // The Picture window: its modes in View, the image and project commands in
    // Photos and Points, and only windows that it has in Tools.
    let mut view = SubmenuBuilder::new(app, "View");
    for (id, title) in [
        ("frame", "Frame"),
        ("photos", "Photos"),
        ("points", "Points"),
        ("seams", "Seams"),
        ("masks", "Masks"),
    ] {
        view = view.item(&item(&format!("cmd/view.mode_{id}"), title, None)?);
    }
    let view = view
        .separator()
        .item(&item(
            "cmd/view.photo_borders",
            "Borders of the Photos",
            None,
        )?)
        .item(&item("cmd/view.notes", "Notes", None)?)
        .separator()
        .fullscreen()
        .build()?;
    images_menu.set_text("Photos")?;
    images_menu.append(&PredefinedMenuItem::separator(app)?)?;
    images_menu.append(&item(
        "cmd/workflow.align",
        "Align Images",
        Some("CmdOrCtrl+Shift+A"),
    )?)?;
    images_menu.append(&item(
        "cmd/project.initialize_and_optimize",
        "Align Everything Anew",
        None,
    )?)?;
    control_points_menu.set_text("Points")?;
    let tools = SubmenuBuilder::new(app, "Tools")
        .item(&open_folder_menu)
        .separator()
        .item(&item("cmd/windows.detail_viewer", "Detail Viewer", None)?)
        .item(&item("cmd/view.batch_stitcher", "Batch Stitcher", None)?)
        .item(&item("cmd/tools.batch_builder", "Batch Builder…", None)?)
        .item(&item(
            "cmd/project.save_and_send_to_batch_stitcher",
            "Save and Send to Batch Stitcher",
            None,
        )?)
        .item(&item(
            "cmd/project.send_temporary_copy",
            "Send Temporary Copy to Batch Stitcher",
            None,
        )?)
        .separator()
        .item(&item("cmd/lens.database_dialog", "Lens Database", None)?)
        .item(&item("cmd/tools.camera_database", "Camera Database", None)?)
        .separator()
        .item(&panobella_menu)
        .separator()
        .item(&item(
            "cmd/view.toggle_preferences",
            "Preferences…",
            Some("CmdOrCtrl+,"),
        )?)
        .build()?;
    MenuBuilder::new(app)
        .items(&[
            &app_menu,
            &file_menu,
            &edit_menu,
            &view,
            &images_menu,
            &control_points_menu,
            &tools,
            &window_menu,
            &help_menu,
        ])
        .build()
}

/// Panics land in `<config_dir>/crashes/*.json` (best-effort;
/// local-only, shared solely via support bundles or the copy-report button).
/// Installed before any fallible setup so early panics are captured too.
fn install_crash_hook() {
    let config_dir = crate::paths::config_dir().unwrap_or_else(|_| std::env::temp_dir());
    panobella_diagnostics::crash::install_panic_hook(&config_dir, env!("CARGO_PKG_VERSION"));
}

/// One asset-protocol grant derived from a standalone-viewer open target
/// (F4): `recursive` mirrors `FsScope::allow_directory`'s recursive flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ViewerAssetScopeGrant {
    pub(crate) path: std::path::PathBuf,
    pub(crate) recursive: bool,
}

/// Exact asset-protocol grants a viewer target needs (F4 narrowing).
///
/// Policy, derived from what `viewer/support.ts` actually fetches through
/// `convertFileSrc`:
/// - **directory target** (viewer bundle / tour bundle dir): the directory
///   itself, recursive — `tour.json`/`config.json`, scene manifests, and
///   deep-zoom tile trees all live inside it. (Previously the *parent* was
///   granted recursively, which exposed the bundle's siblings for no product
///   need.)
/// - **file target with a `.json` extension** (scene/tour/deep-zoom
///   manifest): the file itself plus its parent directory, recursive —
///   manifests reference sibling assets (`panorama.jpg` next to
///   `scene.json`, tile directories next to the manifest).
/// - **any other file target** (raster panorama): the file only — the
///   standalone viewer converts exactly one path for a raw panorama;
///   embedded-metadata reads go through IPC, not the asset protocol.
///
/// Targets outside these grants (absolute asset paths in a hand-authored
/// manifest pointing elsewhere on disk) were never covered by the widening —
/// they relied on the static scope then and do now (see the F4 note in
/// docs/security/threat_model.md §4.1).
pub(crate) fn viewer_asset_scope_grants(target: &std::path::Path) -> Vec<ViewerAssetScopeGrant> {
    if target.is_dir() {
        return vec![ViewerAssetScopeGrant {
            path: target.to_path_buf(),
            recursive: true,
        }];
    }
    let mut grants = vec![ViewerAssetScopeGrant {
        path: target.to_path_buf(),
        recursive: false,
    }];
    let is_json = crate::services::launch::path_extension_lower(target).as_deref() == Some("json");
    if is_json {
        if let Some(parent) = target.parent() {
            grants.push(ViewerAssetScopeGrant {
                path: parent.to_path_buf(),
                recursive: true,
            });
        }
    }
    grants
}

#[derive(Default)]
pub(crate) struct QuitConfirmation(pub(crate) std::sync::atomic::AtomicBool);

fn quit_needs_confirmation(confirmed: bool, main_window_exists: bool, dirty: bool) -> bool {
    !confirmed && main_window_exists && dirty
}

pub fn run() {
    // Copies the old name's settings, before anything creates the folder.
    if let Err(e) = panobella_project::global_db::default_user_config_dir() {
        eprintln!("Panobella: the old settings could not be copied: {e:#}");
    }
    install_crash_hook();
    let settings = match crate::settings::UserSettingsV1::load() {
        Ok(s) => s,
        Err(e) => {
            // A corrupt settings.json must not silently reset recents/session/
            // preferences. Preserve the broken file next to the live one so the
            // user can recover, then continue with defaults.
            let backup = crate::settings::UserSettingsV1::corrupt_backup_path();
            if let Some(backup) = backup {
                if let Some(p) = crate::settings::UserSettingsV1::settings_file_path() {
                    let _ = std::fs::copy(&p, &backup);
                    eprintln!(
                        "Panobella: settings could not be loaded ({e:#}); the unreadable file \
                         was preserved at {} and defaults are in effect",
                        backup.display()
                    );
                }
            }
            crate::settings::UserSettingsV1::default()
        }
    };
    // Initialize the global WindowGrants singleton (populates the main window
    // with the baseline) and apply any persisted per-window grants from
    // settings.json so non-main windows remember their grants across restarts.
    // The main window is intentionally not affected by apply_snapshot — its
    // grants always derive from BASELINE_GRANTED_CAPABILITIES.
    let persisted_grant_snapshot = settings.grants.to_snapshot();
    let grants = crate::ipc::global_window_grants();
    grants.apply_snapshot(&persisted_grant_snapshot);
    let mut runtime = crate::services::session_runtime::load_session_runtime();
    let runtime_len_before = runtime.windows.len();
    crate::services::session_runtime::prune_stale_runtime_windows(
        &mut runtime,
        crate::services::session_runtime::session_runtime_now_unix_sec(),
    );
    if runtime.windows.len() != runtime_len_before {
        let _ = crate::services::session_runtime::save_session_runtime(&runtime);
    }
    let runtime_active = !runtime.windows.is_empty();
    let launch_args = crate::services::launch::parse_launch_args_from_args(std::env::args_os());
    let (launch_context, primary_target, restore_extras) =
        crate::services::launch::build_launch_context(&settings, runtime_active, &launch_args);

    for target in &restore_extras {
        let _ = crate::services::launch::spawn_additional_instance_for_target(target);
    }

    let session = crate::services::launch::initial_session_from_launch(
        &settings,
        primary_target.as_ref(),
        &launch_args,
    );
    // When this instance is a standalone viewer window, its target path must be
    // granted to the asset protocol (see .setup below).
    let primary_viewer_target = primary_target
        .as_ref()
        .filter(|t| t.kind == crate::services::launch::OpenTargetKind::Viewer)
        .cloned();
    let cache_dir = crate::services::dirs::resolved_cache_dir(&settings.preferences);
    let mut pipeline = panobella_pipeline::Pipeline::new(cache_dir);
    crate::services::pipeline::apply_pipeline_runtime_settings(
        &mut pipeline,
        &settings.preferences,
    );

    let theme = settings.preferences.theme;
    let classic = settings.preferences.classic_window;

    let app = tauri::Builder::default()
        .setup(move |app| {
            app.set_menu(build_app_menu(app, classic)?)?;

            // The standalone viewer loads its panorama/bundle inputs through the
            // asset protocol (convertFileSrc). The static scope in
            // tauri.conf.json covers the standard user directories ($HOME +
            // $TEMP — the minimal behavior-preserving set; see the F4 note in
            // docs/security/threat_model.md §4.1), but the viewer target may
            // live anywhere (external drives, /media, ...) — grant this
            // instance's launch target explicitly. The grant set per target
            // shape is pinned by `viewer_asset_scope_grant_policy` below.
            if let Some(target) = primary_viewer_target.as_ref() {
                let scope = app.asset_protocol_scope();
                for grant in viewer_asset_scope_grants(&target.path) {
                    if grant.recursive {
                        let _ = scope.allow_directory(&grant.path, true);
                    } else {
                        let _ = scope.allow_file(&grant.path);
                    }
                }
            }
            open_main_window(app, theme)?;
            Ok(())
        })
        .on_menu_event(|app, event| {
            let id = event.id().as_ref();
            if id == "app/quit" {
                app.exit(0);
            } else if id == "help.for_tab" {
                let _ = app.emit("menu://help.for_tab", ());
            } else if let Some(command_id) = id.strip_prefix("cmd/") {
                let _ = app.emit("menu://command", command_id.to_string());
            }
        })
        .on_window_event(|window, event| {
            // macOS convention: closing the main window must not quit the app —
            // the menu bar and dock icon stay alive and the dock click reopens
            // the window (RunEvent::Reopen below). Cmd+Q is the explicit quit.
            if cfg!(target_os = "macos") {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    if window.label() == "main" {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .manage(QuitConfirmation::default())
        .manage(crate::services::launch::OpenedFiles::default())
        .manage(crate::AppState {
            legacy: Arc::new(crate::PreviewPathState::default()),
            settings: Arc::new(Mutex::new(settings)),
            session: Arc::new(Mutex::new(session)),
            launch_context,
            jobs: crate::jobs::JobManager::default(),
            pipeline: Arc::new(Mutex::new(pipeline)),
            batch_queues: Arc::new(Mutex::new(crate::commands::batch::BatchQueueRegistry::default())),
            artifact_cache: Arc::new(Mutex::new(None)),
            thumb_cache: Mutex::new(crate::services::preview::ThumbCache::default()),
            render_extras: Arc::new(Mutex::new(None)),
            gpu_diagnostics: crate::services::pipeline::new_gpu_diagnostics_slot(),
        })
        .invoke_handler(tauri::generate_handler![
            crate::commands::app_session::app_get_launch_context,
            crate::commands::app_session::app_take_opened_file,
            crate::commands::app_session::app_quit_confirmed,
            crate::commands::app_session::app_get_recent_files,
            crate::commands::app_session::app_mark_recent_file,
            crate::commands::app_session::app_register_session_target,
            crate::commands::app_session::app_unregister_session_target,
            crate::commands::app_session::app_plan_open_paths,
            crate::commands::app_session::app_open_path_in_new_window,
            crate::commands::batch::batch_list_get,
            crate::commands::batch::batch_list_create,
            crate::commands::batch::batch_list_add_project_job,
            crate::commands::batch::batch_list_combine,
            crate::commands::batch::batch_lock_info,
            crate::commands::batch::batch_queue_status,
            crate::commands::batch::batch_queue_start,
            crate::commands::batch::batch_queue_pause,
            crate::commands::batch::batch_queue_resume,
            crate::commands::batch::batch_queue_cancel,
            crate::commands::batch::batch_job_retry,
            crate::commands::batch::batch_job_cancel,
            crate::commands::batch::batch_job_read_log,
            crate::commands::batch::batch_job_read_report_json,
            crate::commands::batch::batch_job_read_run_report_json,
            crate::commands::batch::batch_builder_plan,
            crate::commands::batch::batch_builder_manifest_read,
            crate::commands::batch::batch_builder_manifest_write,
            crate::commands::batch::batch_builder_create_batch_list,
            // Batch Builder wizard (fixed-count detect + generate).
            crate::commands::batch_builder::batch_builder_detect_groups,
            crate::commands::batch_builder::batch_builder_generate_projects,
            crate::commands::camera_db::camera_db_list,
            crate::commands::camera_db::camera_db_add,
            crate::commands::camera_db::camera_db_remove,
            crate::commands::preview::stitch_preview,
            crate::commands::preview::open_gpu_preview,
            crate::commands::preview::load_image_preview,
            crate::commands::preview::image_render_warped_thumb,
            crate::commands::settings::settings_get,
            crate::commands::settings::settings_set_restore_last_session,
            crate::commands::settings::settings_list_gpu_devices,
            crate::commands::settings::settings_get_gpu_render_diagnostics,
            crate::commands::settings::settings_set_preferences,
            crate::commands::settings::settings_get_monitor_preview_status,
            crate::commands::integrations::hooks_status,
            crate::commands::integrations::hooks_validate_config,
            crate::commands::integrations::hooks_preview_test,
            crate::commands::integrations::job_start_hooks_test,
            crate::commands::integrations::plugins_inventory,
            crate::commands::integrations::plugins_export_inventory_snapshot,
            crate::commands::integrations::adapters_status,
            crate::commands::integrations::adapters_save_user_config,
            crate::commands::integrations::external_tools_get_config,
            crate::commands::integrations::external_tools_save_config,
            crate::commands::integrations::external_tools_open_path,
            crate::commands::integrations::job_start_external_tools_handoff,
            crate::commands::integrations::roundtrip_reimport_handoff,
            crate::commands::integrations::roundtrip_reimport_layers,
            crate::commands::integrations::roundtrip_layers_bridge_photoshop,
            crate::commands::cache::cache_stats,
            crate::commands::cache::cache_prune,
            crate::commands::cache::cache_check,
            crate::commands::cache::cache_repair,
            crate::commands::project_lifecycle::project_get,
            crate::commands::project_lifecycle::project_new,
            crate::commands::tutorial::tutorial_start_tiny,
            crate::commands::project_lifecycle::project_open,
            crate::commands::project_lifecycle::project_save,
            crate::commands::project_lifecycle::project_save_temporary_copy,
            crate::commands::project_lifecycle::temporary_copies_cleanup,
            crate::commands::project_lifecycle::project_save_as_template,
            crate::commands::project_lifecycle::project_export_ptgui,
            crate::commands::project_lifecycle::project_reset_alignment,
            crate::commands::project_lifecycle::project_reload_images,
            crate::commands::project_lifecycle::project_fetch_sample_photos,
            crate::commands::project_lifecycle::project_add_images,
            crate::commands::project_lifecycle::project_append_project,
            crate::commands::project_lifecycle::project_align_to_reference,
            crate::commands::project_lifecycle::project_remove_images,
            crate::commands::project_lifecycle::project_reorder_images,
            crate::commands::project_properties::project_set_image_enabled,
            crate::commands::project_properties::project_set_image_viewpoint_correction,
            crate::commands::project_properties::project_set_images_viewpoint_correction,
            crate::commands::project_properties::project_set_images_enabled,
            crate::commands::project_properties::project_set_image_groups,
            crate::commands::project_properties::project_set_image_wb_offsets,
            crate::commands::project_properties::project_set_image_pose,
            crate::commands::project_properties::project_set_image_photometric,
            crate::commands::project_properties::project_set_image_camera_override,
            crate::commands::project_properties::project_set_lens_group_camera_override,
            crate::commands::project_properties::project_reapply_camera_metadata,
            crate::commands::project_properties::project_set_metadata_placement_project_enabled,
            crate::commands::project_properties::project_set_metadata_placement_auto_level,
            crate::commands::project_properties::project_set_metadata_placement_level_from_lines,
            crate::commands::project_properties::project_set_metadata_placement_already_positioned_mode,
            crate::commands::project_properties::project_set_metadata_placement_image_enabled,
            crate::commands::project_properties::metadata_set_output,
            crate::commands::project_properties::project_auto_detect_brackets,
            crate::commands::geometry::project_get_source_pixel,
            crate::commands::geometry::project_detail_to_base_coord,
            crate::commands::geometry::project_get_wdir_at_uv,
            crate::commands::geometry::project_wdir_to_yaw_pitch,
            crate::commands::project_properties::project_set_stitch_mode,
            crate::commands::project_properties::project_set_planar_settings,
            crate::commands::project_properties::project_add_straighten_constraint,
            crate::commands::project_properties::project_clear_straighten_constraints,
            crate::commands::project_properties::project_set_photometric,
            crate::commands::project_properties::project_set_color_management,
            crate::commands::project_properties::project_set_optimize,
            crate::commands::project_properties::project_set_control_point_assistant,
            crate::commands::project_properties::project_set_cp_exclusion_rects,
            crate::commands::project_properties::project_clear_cp_exclusion_rects,
            crate::commands::project_properties::project_remove_cp_exclusion_rect,
            crate::commands::project_properties::project_set_parallax,
            crate::commands::project_properties::project_set_rig,
            crate::commands::project_properties::project_set_stereo,
            crate::commands::project_properties::project_import_rig,
            crate::commands::project_properties::project_export_rig,
            crate::commands::lens::lens_profiles_get_status,
            crate::commands::lens::project_lens_profile_create_from_lens_group,
            crate::commands::lens::project_lens_profile_add,
            crate::commands::lens::project_lens_profile_import_opencv,
            crate::commands::lens::project_lens_profile_import_panobella_exchange,
            crate::commands::lens::project_lens_profile_apply_to_lens_group,
            crate::commands::lens::project_lens_profile_apply_to_lens_groups,
            crate::commands::lens::project_lens_profile_reapply_bindings,
            crate::commands::lens::project_lens_group_set_model,
            crate::commands::lens::project_lens_profile_rename,
            crate::commands::lens::project_lens_profile_export_panobella_exchange,
            crate::commands::lens::project_lens_profile_export_opencv,
            crate::commands::lens::project_lens_db_auto_match,
            crate::commands::lens::project_lens_db_apply_resolved_match,
            crate::commands::lens::project_lens_db_record_outcome,
            crate::commands::lens::project_lens_db_clear_decision,
            crate::commands::lens::project_lens_db_prepare_save,
            crate::commands::lens::project_lens_db_commit_save,
            crate::commands::lens::project_lens_db_restore_backup,
            crate::commands::lens::lens_db_list,
            crate::commands::lens::lens_db_add_entry,
            crate::commands::lens::lens_db_delete,
            crate::commands::lens::project_lens_profile_remove,
            crate::commands::lens::calibration_solve_lens_group,
            crate::commands::lens::calibration_save_profile,
            crate::commands::recipes::recipes_list_builtin,
            crate::commands::recipes::recipe_export_builtin,
            crate::commands::recipes::project_apply_builtin_recipe,
            crate::commands::recipes::project_apply_recipe_file,
            crate::commands::patches::project_add_patch,
            crate::commands::patches::project_update_patch,
            crate::commands::patches::project_reorder_patches,
            crate::commands::patches::project_remove_patch,
            crate::commands::patches::project_set_annotations,
            crate::commands::patches::project_patch_draw_brush,
            crate::commands::patches::project_patch_get_mask_preview,
            crate::commands::patches::vignetting_get_preview,
            crate::commands::project_lifecycle::project_restore_autosave,
            crate::commands::project_lifecycle::project_list_recovery_points,
            crate::commands::project_lifecycle::project_restore_recovery_point_to_disk,
            crate::commands::project_lifecycle::project_undo,
            crate::commands::project_lifecycle::project_defaults,
            crate::commands::project_lifecycle::project_redo,
            crate::commands::grid::grid_inspect,
crate::commands::grid::project_snap_poses_to_grid,
crate::commands::jobs::jobs_list,
            crate::commands::jobs::job_get,
            crate::commands::jobs::job_cancel,
            crate::commands::jobs::job_start_align,
            crate::commands::jobs::job_start_closer_search,
            crate::commands::jobs::job_start_create,
            crate::commands::crash::crash_reports_recent,
            crate::commands::crash::crash_report_read,
            crate::commands::jobs::job_start_snapshot,
            crate::commands::jobs::job_start_export_bottom_face,
            crate::commands::patches::project_add_nadir_patch,
            crate::commands::preview::image_embedded_metadata_summary,
            crate::commands::editor::editor_set_projection,
            crate::commands::editor::editor_set_rotation,
            crate::commands::editor::editor_set_view_offset,
            crate::commands::editor::editor_reset_view,
            crate::commands::editor::editor_set_rectilinear_hfov,
            crate::commands::editor::editor_set_projection_compression,
            crate::commands::editor::editor_set_crop_rect,
            crate::commands::editor::editor_reset_crop,
            crate::commands::editor::editor_set_output_size,
            crate::commands::editor::editor_auto_crop,
            crate::commands::editor::editor_reframe,
            crate::commands::editor::editor_auto_center,
            crate::commands::editor::planar_fit_canvas_to_bounds,
            crate::commands::editor::editor_set_overlays,
            crate::commands::editor::editor_set_detail_viewer,
            crate::commands::editor::editor_set_post_process_preview_mode,
            crate::commands::response_curve::project_estimate_response_curve,
            crate::commands::response_curve::project_store_response_curve_asset,
            crate::commands::response_curve::project_set_image_response_curve,
            crate::commands::response_curve::project_set_lens_group_response_curve,
            crate::commands::response_curve::project_set_output_color_profiles,
            crate::commands::response_curve::project_set_output_blend_planes,
            crate::commands::response_curve::project_set_output_hdr_blend_planes,
            crate::commands::response_curve::project_set_photometric_hdr_merge_using,
            crate::commands::project_properties::cp_assistant_analyze,
            crate::commands::project_properties::cp_assistant_regenerate,
            crate::commands::control_points::cp_list,
            crate::commands::control_points::cp_add,
            crate::commands::control_points::cp_delete,
            crate::commands::control_points::cp_delete_many,
            crate::commands::control_points::cp_delete_all,
            crate::commands::control_points::cp_delete_worst,
            crate::commands::control_points::cp_cleanup_non_adjacent,
            crate::commands::jobs::optimizer_run,
            crate::commands::editor::editor_render_preview,
            crate::commands::editor::editor_get_render_extras,
            crate::commands::editor::detail_view_render,
            crate::commands::editor::detail_view_save_snapshot,
            crate::commands::editor::sample_pixel_color,
            crate::commands::editor::project_apply_white_balance_dropper,
            crate::commands::editor::project_apply_hdr_exposure_dropper,
            crate::commands::masks::mask_get_overlay,
            crate::commands::masks::mask_suggest_semantic_plugin_ids,
            crate::commands::masks::mask_suggest_deghost_exclude_get_overlay,
            crate::commands::masks::mask_suggest_semantic_get_overlay,
            crate::commands::masks::mask_suggest_apply,
            crate::commands::masks::mask_suggest_apply_lens_group,
            crate::commands::masks::mask_suggest_apply_all,
            crate::commands::masks::mask_draw_brush,
            crate::commands::masks::mask_draw_brush_stroke,
            crate::commands::masks::mask_clear,
            crate::commands::masks::mask_invert_exclude,
            crate::commands::masks::mask_fill,
            crate::commands::masks::mask_copy,
            crate::commands::masks::mask_paste,
            crate::commands::masks::mask_save_png,
            crate::commands::masks::mask_load_png,
            crate::commands::seam_constraints::seam_constraint_get_overlay,
            crate::commands::seam_spots::seam_spot_candidates,
            crate::commands::seam_constraints::seam_constraint_apply_stroke,
            crate::commands::seam_constraints::seam_constraint_clear,
            crate::commands::preview::image_dimensions,
            crate::commands::metadata::metadata_fix_preview,
            crate::commands::metadata::metadata_fix_apply,
            crate::commands::preview::load_image_preview_by_id,
            crate::commands::dialogs_system::dialog_open_files,
            crate::commands::dialogs_system::dialog_open_folder,
            crate::commands::dialogs_system::dialog_save_file,
            crate::commands::dialogs_system::read_text_file,
            crate::commands::dialogs_system::open_path,
            crate::commands::dialogs_system::open_containing_folder,
            crate::commands::help::help_get_page,
            crate::commands::help::help_get_asset_base64,
            crate::commands::dialogs_system::open_external,
            crate::commands::grants::grants_list,
            crate::commands::grants::grants_grant,
            crate::commands::grants::grants_revoke,
            crate::commands::grants::ipc_command_policy,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    // Bridge AppKit-initiated termination (Dock menu Quit, logout/restart, the
    // standard quit AppleEvent) into the same RunEvent::ExitRequested dirty guard the
    // custom Quit menu uses. Tao 0.34.5's delegate class has no applicationShouldTerminate:
    // so without this, those paths terminate the process past the unsaved-changes prompt.
    #[cfg(target_os = "macos")]
    {
        let _install = crate::macos_terminate::install_terminate_bridge(app.handle().clone());
    }

    app.run(|app, event| {
        if let tauri::RunEvent::ExitRequested { api, .. } = &event {
            let main_window = app.get_webview_window("main");
            let dirty = app
                .state::<crate::AppState>()
                .session
                .lock()
                .map(|session| session.dirty)
                .unwrap_or(true);
            let confirmed = app
                .state::<QuitConfirmation>()
                .0
                .swap(false, std::sync::atomic::Ordering::SeqCst);
            if quit_needs_confirmation(confirmed, main_window.is_some(), dirty) {
                api.prevent_exit();
                if let Some(window) = main_window {
                    let _ = window.show();
                    let _ = window.set_focus();
                    let _ = window.emit("panobella://quit-requested", ());
                }
            }
        }
        // Finder: a double-click or Open With, at launch and later.
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Opened { urls } = &event {
            use crate::services::launch::{OpenedAction, OpenedFiles};
            let paths = urls.iter().filter_map(|url| url.to_file_path().ok());
            match app.state::<OpenedFiles>().receive(paths) {
                OpenedAction::Ignore => {}
                OpenedAction::TellWindow => {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.set_focus();
                        let _ = window.emit("panobella://open-file", ());
                    }
                }
                OpenedAction::NewWindow(path) => {
                    let target = crate::services::launch::ResolvedOpenTarget {
                        path,
                        kind: crate::services::launch::OpenTargetKind::Project,
                    };
                    let _ = crate::services::launch::spawn_additional_instance_for_target(&target);
                }
            }
        }
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = event {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_quit_only_bypasses_dirty_guard_after_explicit_confirmation() {
        assert!(quit_needs_confirmation(false, true, true));
        assert!(!quit_needs_confirmation(false, true, false));
        assert!(!quit_needs_confirmation(true, true, true));
        assert!(!quit_needs_confirmation(false, false, true));
    }

    /// F4: the per-launch asset-protocol widening stays scoped to exactly
    /// what the standalone viewer fetches. This pins the grant *policy* —
    /// the closest automated check for "open a pano/bundle from an arbitrary
    /// location and view it" without launching the native shell (the grants
    /// listed here are precisely the paths `viewer/support.ts` converts for
    /// each target shape).
    #[test]
    fn viewer_asset_scope_grant_policy() {
        let dir = tempfile::tempdir().unwrap();

        // Raster panorama: the file only (previously file + recursive parent).
        let pano = dir.path().join("harbor.jpg");
        std::fs::write(&pano, b"jpeg").unwrap();
        assert_eq!(
            viewer_asset_scope_grants(&pano),
            vec![ViewerAssetScopeGrant {
                path: pano.clone(),
                recursive: false,
            }]
        );

        // Manifest JSON: the file plus its parent recursively (sibling assets,
        // deep-zoom tile trees).
        let manifest = dir.path().join("harbor.viewer.json");
        std::fs::write(&manifest, b"{}").unwrap();
        assert_eq!(
            viewer_asset_scope_grants(&manifest),
            vec![
                ViewerAssetScopeGrant {
                    path: manifest.clone(),
                    recursive: false,
                },
                ViewerAssetScopeGrant {
                    path: dir.path().to_path_buf(),
                    recursive: true,
                },
            ]
        );

        // Directory target (viewer/tour bundle): the directory itself
        // recursively — previously the *parent* was granted recursively,
        // exposing the bundle's siblings.
        let bundle = dir.path().join("bundle");
        std::fs::create_dir_all(&bundle).unwrap();
        assert_eq!(
            viewer_asset_scope_grants(&bundle),
            vec![ViewerAssetScopeGrant {
                path: bundle,
                recursive: true,
            }]
        );
    }
}
