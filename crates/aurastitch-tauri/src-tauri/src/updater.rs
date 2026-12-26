//! Self-updater — the application's ONLY Tauri plugin, isolated in
//! this module to keep the zero-plugin shell-portability invariant broken in
//! exactly one place.
//!
//! Behavior is local-first and opt-in: `updates_check_now` refuses to run
//! unless the user enabled `preferences.updates.auto_check` (default off).
//! Checking, downloading, and installing all happen in Rust — the JS side
//! stays plugin-free and the normal IPC authorization applies.
//!
//! Surface inventory (threat model O4): this module is the entire updater —
//! one IPC command (`updates_check_now`, classified `ExportCreate` in
//! `ipc.rs`), one plugin registration (`plugin()`, called exactly once from
//! `app_runtime.rs`), and the endpoint/minisign pubkey pinned in
//! `tauri.conf.json` `plugins.updater`. There is no other update-related code
//! path in the app (no JS plugin usage, no background timer): the settings
//! flag below is the only network gate, so its refuse branch is pinned by
//! `updates_check_gate` unit tests plus the settings-level default/managed
//! tests (`managed_defaults_cannot_pre_set_security_class_preferences`).

/// Pure decision core of `updates_check_now`'s refuse-when-disabled gate
/// (O4): `Err` carries the exact user-facing refusal so the command and its
/// test cannot drift apart.
pub(crate) fn updates_check_gate(auto_check_enabled: bool) -> Result<(), String> {
    if auto_check_enabled {
        return Ok(());
    }
    Err("Automatic updates are disabled — enable them in Preferences first.".to_string())
}

/// Explicit "check for updates" affordance: gated on the settings preference
/// (default off). Downloads and installs a pending update when one exists;
/// installation is allowed only with saved work and no active jobs. Platforms
/// that return after installation ask the user to quit and reopen normally.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn updates_check_now(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    window: tauri::Window,
) -> Result<String, String> {
    crate::ipc::authorize_in_window(
        "updates_check_now",
        crate::ipc::CommandCapability::ExportCreate,
        window.label(),
    )?;
    let enabled = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?
        .preferences
        .updates
        .auto_check;
    updates_check_gate(enabled)?;

    use tauri_plugin_updater::UpdaterExt;
    let updater = app
        .updater()
        .map_err(|e| format!("updater unavailable: {e}"))?;
    let update = updater
        .check()
        .await
        .map_err(|e| format!("update check failed: {e}"))?;
    let Some(update) = update else {
        return Ok(format!(
            "You are up to date (version {}).",
            app.package_info().version
        ));
    };

    let new_version = update.version.clone();
    // Progress reporting is out of scope (settings toggle + check-now
    // only); the callbacks are no-ops.
    let bytes = update
        .download(|_chunk, _total| {}, || {})
        .await
        .map_err(|e| format!("update download failed: {e}"))?;
    let session = state.session.clone();
    let jobs = state.jobs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // Hold the session before the jobs lock (the edit/job-start order).
        // Recheck AFTER downloading and keep both guards through installation:
        // Windows installers exit the process themselves, bypassing quit guards.
        let session = session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        updates_install_gate(session.dirty)?;
        jobs.with_idle(|| {
            update
                .install(bytes)
                .map_err(|e| format!("update install failed: {e}"))
        })
    })
    .await
    .map_err(|e| format!("update install task failed: {e}"))??;
    // Tauri's restart() explicitly ignores prevent_exit(), so it cannot use
    // our unsaved-work prompt. A normal user quit retains that protection.
    Ok(format!(
        "Update {new_version} installed. Quit and reopen AuraStitch to use it."
    ))
}

fn updates_install_gate(dirty: bool) -> Result<(), String> {
    if dirty {
        Err("Save your project before installing an update.".to_string())
    } else {
        Ok(())
    }
}

/// Register the updater plugin. Called exactly once from the app builder —
/// do not register Tauri plugins anywhere else.
pub(crate) fn plugin() -> tauri::plugin::TauriPlugin<tauri::Wry, tauri_plugin_updater::Config> {
    // Plugin config (endpoints/pubkey) comes from tauri.conf.json's
    // `plugins.updater` — nothing is configured in code.
    tauri_plugin_updater::Builder::new().build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installation_requires_saved_work() {
        assert!(updates_install_gate(true).is_err());
        assert!(updates_install_gate(false).is_ok());
    }

    /// O4: the updater's network gate must refuse when the user has not
    /// enabled `preferences.updates.auto_check` (default off) — the updater
    /// is the app's only network egress, so this branch is the T5 defense.
    #[test]
    fn updates_check_gate_refuses_when_disabled() {
        // Default settings ship auto_check = false; the gate must refuse.
        let defaults = crate::settings::UserSettingsV1::default();
        assert!(!defaults.preferences.updates.auto_check);
        let err = updates_check_gate(defaults.preferences.updates.auto_check)
            .expect_err("disabled gate must refuse");
        assert!(err.contains("Automatic updates are disabled"));

        // Explicitly-disabled settings refuse too.
        assert!(updates_check_gate(false).is_err());
    }

    /// The opt-in side of the gate: with the preference on, the gate opens
    /// (the command then proceeds to the signature-pinned endpoint check).
    #[test]
    fn updates_check_gate_opens_when_enabled() {
        assert!(updates_check_gate(true).is_ok());
    }
}
