//! Window capability grants and the IPC policy introspection commands
//! (grant surface).
//!
//! `ipc_command_policy` exposes the static policy tables to the frontend;
//! `grants_list` / `grants_grant` / `grants_revoke` manage per-window
//! capability grants (see `ipc.rs`). Grants persist through settings.json so
//! non-main windows remember them across restarts.

use crate::ipc;
use crate::AppState;

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn ipc_command_policy() -> serde_json::Value {
    serde_json::json!({
        "policies": ipc::POLICIES,
        "safe_no_policy_commands": ipc::SAFE_NO_POLICY_COMMANDS,
        "baseline_granted_capabilities": ipc::BASELINE_GRANTED_CAPABILITIES,
        "risk_levels_requiring_grant": [
            "process_launch",
            "external_automation",
            "filesystem_mutation",
        ],
    })
}

/// Return the capabilities currently granted to a specific window. The main
/// window has the baseline set by default; other windows start empty
/// (fail-closed) and must be elevated via [`grants_grant`].
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn grants_list(
    window_label: Option<String>,
) -> Result<Vec<ipc::CommandCapability>, String> {
    // No authorize() call here by design: this is the bootstrap inspection
    // endpoint. It is read-only and returns only capability enum values.
    let label = window_label.as_deref().unwrap_or(ipc::DEFAULT_WINDOW_LABEL);
    Ok(ipc::global_window_grants().list_for_window(label))
}

/// Grant a capability to a specific window for the remainder of the session.
/// Gated by AppAdmin so only privileged UI flows can elevate. Intended for a
/// future "approve this capability for this window" dialog. Persists the
/// resulting grant set to settings.json so non-main windows survive restart.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn grants_grant(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    window_label: Option<String>,
    capability: ipc::CommandCapability,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "grants_grant",
        ipc::CommandCapability::AppAdmin,
        window.label(),
    )?;
    let label = window_label.as_deref().unwrap_or(ipc::DEFAULT_WINDOW_LABEL);
    ipc::global_window_grants().grant(label, capability);
    persist_grants_snapshot(&state)?;
    Ok(())
}

/// Revoke a capability from a specific window for the remainder of the
/// session. Gated by AppAdmin. Revoking from the main window reduces app
/// functionality; revoking from a non-main window re-enables fail-closed.
/// Persists the resulting grant set to settings.json.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn grants_revoke(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    window_label: Option<String>,
    capability: ipc::CommandCapability,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "grants_revoke",
        ipc::CommandCapability::AppAdmin,
        window.label(),
    )?;
    let label = window_label.as_deref().unwrap_or(ipc::DEFAULT_WINDOW_LABEL);
    ipc::global_window_grants().revoke(label, capability);
    persist_grants_snapshot(&state)?;
    Ok(())
}

/// Snapshot the current per-window grant state into the persisted settings
/// blob and write it atomically. Best-effort: failures are surfaced to the
/// caller (the grants_grant/grants_revoke IPC) but do not roll back the
/// in-memory mutation, since in-memory state is the source of truth for the
/// remainder of the session.
fn persist_grants_snapshot(state: &tauri::State<'_, AppState>) -> Result<(), String> {
    let snapshot = ipc::global_window_grants().snapshot();
    let mut settings = state
        .settings
        .lock()
        .map_err(|_| "settings lock poisoned".to_string())?
        .clone();
    settings.grants = crate::settings::PersistedGrantsV1::from_snapshot(&snapshot);
    settings
        .save()
        .map_err(|e| format!("persist grants: {e:#}"))
}
