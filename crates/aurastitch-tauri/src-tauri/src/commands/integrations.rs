//! Integration-surface commands: external hooks, plugin inventory, adapter
//! pins, external tools (editors + CLI handoff), and editor round-trip
//! reimports (interop).

use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::ipc;
use crate::paths;
use crate::services::fs::canonical_existing_local_path;
use crate::services::hooks::{engine_hook_settings_from_preferences, hooks_runtime_enabled};
use crate::AppState;
use tauri::Manager as _;

#[derive(Debug, Clone, Serialize)]
struct HooksConfigFileStatusResponse {
    path: String,
    exists: bool,
    enabled: Option<bool>,
    pre_hooks: Option<usize>,
    post_hooks: Option<usize>,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HooksStatusResponse {
    version: u32,
    runtime_enabled: bool,
    acknowledged_risks: bool,
    allow_user_config: bool,
    allow_project_config: bool,
    user: HooksConfigFileStatusResponse,
    project: Option<HooksConfigFileStatusResponse>,
}

fn hooks_file_status(path: &Path) -> HooksConfigFileStatusResponse {
    if !path.is_file() {
        return HooksConfigFileStatusResponse {
            path: path.display().to_string(),
            exists: false,
            enabled: None,
            pre_hooks: None,
            post_hooks: None,
            error: None,
        };
    }
    match aurastitch_project::hooks::HooksConfigV1::load_json(path) {
        Ok(cfg) => HooksConfigFileStatusResponse {
            path: path.display().to_string(),
            exists: true,
            enabled: Some(cfg.enabled),
            pre_hooks: Some(cfg.pre.len()),
            post_hooks: Some(cfg.post.len()),
            error: None,
        },
        Err(e) => HooksConfigFileStatusResponse {
            path: path.display().to_string(),
            exists: true,
            enabled: None,
            pre_hooks: None,
            post_hooks: None,
            error: Some(format!("{e:#}")),
        },
    }
}

fn validate_hooks_config_detailed(
    path: &Path,
) -> Result<
    (
        aurastitch_project::hooks::HooksConfigV1,
        Vec<String>,
        Vec<String>,
    ),
    String,
> {
    if !path.is_file() {
        return Err(format!("file not found: {}", path.display()));
    }
    let cfg =
        aurastitch_project::hooks::HooksConfigV1::load_json(path).map_err(|e| format!("{e:#}"))?;
    let mut warnings = Vec::new();
    let mut effective_dirs = std::collections::BTreeSet::new();
    for (stage_name, hooks) in [("pre", &cfg.pre), ("post", &cfg.post)] {
        for hook in hooks {
            let wd = hook.work_dir.trim();
            effective_dirs.insert(wd.to_string());
            if !Path::new(&hook.executable).is_absolute() {
                warnings.push(format!(
                    "{stage_name}/{id}: executable is not absolute; portability may vary",
                    id = hook.id
                ));
            }
            if wd != "output" && wd != "output_dir" && wd != "project" && wd != "project_dir" {
                let rel = Path::new(wd);
                if rel.is_absolute()
                    || rel
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    return Err(format!(
                        "{stage_name}/{id}: work_dir must stay inside the project directory ({wd})",
                        id = hook.id
                    ));
                }
                warnings.push(format!(
                    "{stage_name}/{id}: work_dir resolves relative to the project directory ({wd})",
                    id = hook.id
                ));
            }
        }
    }
    Ok((cfg, warnings, effective_dirs.into_iter().collect()))
}

fn hook_stage_from_optional(
    stage: Option<String>,
) -> Result<aurastitch_engine::hooks::HookStage, String> {
    let stage = stage
        .unwrap_or_else(|| "pre".to_string())
        .trim()
        .to_ascii_lowercase();
    match stage.as_str() {
        "pre" => Ok(aurastitch_engine::hooks::HookStage::Pre),
        "post" => Ok(aurastitch_engine::hooks::HookStage::Post),
        _ => Err("stage must be 'pre' or 'post'".to_string()),
    }
}

fn hook_preview_entries(
    loaded_hooks: &aurastitch_engine::hooks::LoadedHooks,
    stage: aurastitch_engine::hooks::HookStage,
    project_path: &Path,
    out_dir: &Path,
) -> Vec<serde_json::Value> {
    let mut entries = Vec::new();
    let mut order: Vec<(&str, &(PathBuf, aurastitch_project::hooks::HooksConfigV1))> = Vec::new();
    match stage {
        aurastitch_engine::hooks::HookStage::Pre => {
            if let Some(user) = loaded_hooks.user.as_ref() {
                order.push(("user", user));
            }
            if let Some(project) = loaded_hooks.project.as_ref() {
                order.push(("project", project));
            }
        }
        aurastitch_engine::hooks::HookStage::Post => {
            if let Some(project) = loaded_hooks.project.as_ref() {
                order.push(("project", project));
            }
            if let Some(user) = loaded_hooks.user.as_ref() {
                order.push(("user", user));
            }
        }
    }
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    for (source, (config_path, cfg)) in order {
        if !cfg.enabled {
            continue;
        }
        let hooks = match stage {
            aurastitch_engine::hooks::HookStage::Pre => &cfg.pre,
            aurastitch_engine::hooks::HookStage::Post => &cfg.post,
        };
        for hook in hooks {
            let work_dir = match hook.work_dir.trim().to_ascii_lowercase().as_str() {
                "output" | "output_dir" => out_dir.to_path_buf(),
                "project" | "project_dir" => project_dir.to_path_buf(),
                other => {
                    let rel = Path::new(other);
                    if rel.is_absolute()
                        || rel
                            .components()
                            .any(|c| matches!(c, std::path::Component::ParentDir))
                    {
                        continue;
                    }
                    project_dir.join(rel)
                }
            };
            entries.push(serde_json::json!({
                "source": source,
                "config_path": config_path.display().to_string(),
                "hook_id": hook.id,
                "executable": hook.executable.display().to_string(),
                "args": hook.args.clone(),
                "work_dir": work_dir.display().to_string(),
                "work_dir_selector": hook.work_dir.clone(),
                "timeout_ms": hook.timeout_ms,
                "on_failure": hook.on_failure.clone(),
            }));
        }
    }
    entries
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn hooks_status(
    state: tauri::State<'_, AppState>,
) -> Result<HooksStatusResponse, String> {
    let (prefs, project_path) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        (settings.preferences.clone(), session.project_path.clone())
    };

    let user_path =
        aurastitch_project::hooks::default_user_hooks_config_path().map_err(|e| e.to_string())?;
    let user = hooks_file_status(&user_path);
    let project = project_path.as_ref().map(|pp| {
        let p = aurastitch_project::hooks::default_project_hooks_config_path(pp);
        hooks_file_status(&p)
    });
    Ok(HooksStatusResponse {
        version: 1,
        runtime_enabled: hooks_runtime_enabled(&prefs),
        acknowledged_risks: prefs.hooks.acknowledged_risks,
        allow_user_config: prefs.hooks.allow_user_config,
        allow_project_config: prefs.hooks.allow_project_config,
        user,
        project,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn hooks_validate_config(
    window: tauri::Window,
    path: String,
) -> Result<serde_json::Value, String> {
    ipc::authorize_in_window(
        "hooks_validate_config",
        ipc::CommandCapability::Hooks,
        window.label(),
    )?;
    let path = paths::user_picked_existing_file(&path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let (cfg, warnings, effective_dirs) = validate_hooks_config_detailed(&path)?;
    Ok(serde_json::json!({
        "version": 1,
        "path": path.display().to_string(),
        "enabled": cfg.enabled,
        "pre_hooks": cfg.pre.len(),
        "post_hooks": cfg.post.len(),
        "warnings": warnings,
        "effective_work_dirs": effective_dirs,
        "hooks": {
            "pre": cfg.pre.iter().map(|hook| serde_json::json!({
                "id": hook.id,
                "executable": hook.executable.display().to_string(),
                "args": hook.args,
                "timeout_ms": hook.timeout_ms,
                "work_dir": hook.work_dir,
                "on_failure": hook.on_failure,
            })).collect::<Vec<_>>(),
            "post": cfg.post.iter().map(|hook| serde_json::json!({
                "id": hook.id,
                "executable": hook.executable.display().to_string(),
                "args": hook.args,
                "timeout_ms": hook.timeout_ms,
                "work_dir": hook.work_dir,
                "on_failure": hook.on_failure,
            })).collect::<Vec<_>>(),
        }
    }))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn hooks_preview_test(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    stage: Option<String>,
) -> Result<serde_json::Value, String> {
    ipc::authorize_in_window(
        "hooks_preview_test",
        ipc::CommandCapability::Hooks,
        window.label(),
    )?;
    let (hook_settings, project_path) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        (
            engine_hook_settings_from_preferences(&settings.preferences),
            session.project_path.clone(),
        )
    };
    let stage = hook_stage_from_optional(stage)?;
    let project_path = project_path.unwrap_or_else(|| {
        paths::config_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("unsaved.project.json")
    });
    let out_dir = project_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(".aurastitch")
        .join("hooks-preview");
    let loaded_hooks = aurastitch_engine::hooks::load_hooks_for_job(&hook_settings, &project_path)
        .map_err(|e| format!("{e:#}"))?;
    let entries = hook_preview_entries(&loaded_hooks, stage, &project_path, &out_dir);
    Ok(serde_json::json!({
        "version": 1,
        "stage": stage.as_str(),
        "project_path": project_path.display().to_string(),
        "runtime_enabled": hook_settings.enabled,
        "entries": entries,
    }))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn job_start_hooks_test(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    stage: Option<String>,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "job_start_hooks_test",
        ipc::CommandCapability::Hooks,
        window.label(),
    )?;
    let (hook_settings, project_path) = {
        let settings = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        (
            engine_hook_settings_from_preferences(&settings.preferences),
            session.project_path.clone(),
        )
    };

    let stage = hook_stage_from_optional(stage)?;

    let job_id = state.jobs.start_job(app.clone(), "hooks_test", move |ctx| {
        if !hook_settings.enabled {
            anyhow::bail!("hooks are disabled (enable + acknowledge risks in Preferences)");
        }
        let project_path = project_path.unwrap_or_else(|| {
            paths::config_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("unsaved.project.json")
        });

        ctx.log_info("hooks test: loading hook configs");
        let loaded_hooks =
            aurastitch_engine::hooks::load_hooks_for_job(&hook_settings, &project_path)?;

        if !loaded_hooks.has_any_enabled_hooks_for(stage) {
            anyhow::bail!("no enabled hooks found for selected stage");
        }

        let out_dir = project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".aurastitch")
            .join("jobs")
            .join(format!("hooks_test_{}", ctx.id));
        std::fs::create_dir_all(&out_dir)?;
        let output_path = out_dir.join("synthetic_output.bin");
        std::fs::write(&output_path, b"synthetic")?;
        ctx.log_info(&format!("hooks test: running stage {}", stage.as_str()));
        aurastitch_engine::hooks::run_hook_stage(
            &loaded_hooks,
            stage,
            &project_path,
            &out_dir,
            &output_path,
            None,
            None,
            None,
            None,
        )?;
        Ok(Some(
            serde_json::json!({
                "version": 1,
                "stage": stage.as_str(),
                "out_dir": out_dir.display().to_string(),
                "events": out_dir.join("hooks/hook_events.jsonl").display().to_string(),
                "preview": hook_preview_entries(&loaded_hooks, stage, &project_path, &out_dir),
            })
            .to_string(),
        ))
    });
    Ok(job_id)
}

#[derive(Debug, Clone, Serialize)]
struct PluginInventoryToolStatusResponse {
    tool_id: String,
    configured: bool,
    executable: Option<String>,
    executable_exists: bool,
    pinned_version: Option<String>,
    version_args: Vec<String>,
    reported_version: Option<String>,
    verified: bool,
    message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct PluginInventoryItemResponse {
    kind: String,
    id: String,
    negotiated_api_major: Option<u32>,
    supported_api_majors: Vec<u32>,
    output_version: Option<u32>,
    capabilities: Vec<String>,
    tool_ids: Vec<String>,
    available: bool,
    status: String,
    message: Option<String>,
    deterministic_ready: bool,
    selected_by_project: bool,
    tool_statuses: Vec<PluginInventoryToolStatusResponse>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PluginInventoryResponse {
    version: u32,
    items: Vec<PluginInventoryItemResponse>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AdaptersStatusResponse {
    version: u32,
    user_config_path: String,
    project_config_path: Option<String>,
    project_config: aurastitch_project::adapters::AdaptersConfigV1,
    effective_config: aurastitch_project::adapters::AdaptersConfigV1,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ExternalToolsConfigResponse {
    version: u32,
    config_path: String,
    data: aurastitch_project::external_tools::ExternalToolsConfigV1,
}

fn query_tool_version_best_effort(
    executable: &Path,
    version_args: &[String],
) -> Result<String, String> {
    let args = if version_args.is_empty() {
        vec!["--version".to_string()]
    } else {
        version_args.to_vec()
    };
    // Run with a hard timeout: a hung external tool must never freeze the app.
    let mut child = match std::process::Command::new(executable)
        .args(&args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return Err(e.to_string()),
    };
    const VERSION_QUERY_TIMEOUT_MS: u64 = 5_000;
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_millis(VERSION_QUERY_TIMEOUT_MS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "version query timed out after {VERSION_QUERY_TIMEOUT_MS}ms"
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let _ = status;
    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    if let Some(mut o) = child.stdout.take() {
        let _ = std::io::Read::read_to_end(&mut o, &mut stdout_buf);
    }
    if let Some(mut e) = child.stderr.take() {
        let _ = std::io::Read::read_to_end(&mut e, &mut stderr_buf);
    }
    let success = child.wait().map(|s| s.success()).unwrap_or(false);
    if !success {
        return Err(String::from_utf8_lossy(&stderr_buf).trim().to_string());
    }
    let stdout = String::from_utf8_lossy(&stdout_buf).trim().to_string();
    let stderr = String::from_utf8_lossy(&stderr_buf).trim().to_string();
    let text = if stdout.is_empty() { stderr } else { stdout };
    if text.is_empty() {
        Err("version query returned no output".to_string())
    } else {
        Ok(text)
    }
}

fn load_effective_adapters_config(
    project_path: Option<&Path>,
) -> Result<
    (
        aurastitch_project::adapters::AdaptersConfigV1,
        PathBuf,
        Option<PathBuf>,
    ),
    String,
> {
    let user_path = aurastitch_project::adapters::default_adapters_config_path_user()
        .map_err(|e| e.to_string())?;
    let mut cfg = aurastitch_project::adapters::AdaptersConfigV1::default();
    if user_path.is_file() {
        cfg = aurastitch_project::adapters::AdaptersConfigV1::load_json(&user_path)
            .map_err(|e| format!("load {}: {e:#}", user_path.display()))?;
    }
    let project_cfg_path =
        project_path.map(aurastitch_project::adapters::default_adapters_config_path_project);
    if let Some(project_cfg_path) = project_cfg_path.as_ref() {
        if project_cfg_path.is_file() {
            let project_cfg =
                aurastitch_project::adapters::AdaptersConfigV1::load_json(project_cfg_path)
                    .map_err(|e| format!("load {}: {e:#}", project_cfg_path.display()))?;
            cfg.allow_nondeterministic = project_cfg.allow_nondeterministic;
            for (tool_id, pin) in project_cfg.tools {
                cfg.tools.insert(tool_id, pin);
            }
        }
    }
    Ok((cfg, user_path, project_cfg_path))
}

fn load_project_adapters_config(
    project_path: Option<&Path>,
) -> Result<
    (
        aurastitch_project::adapters::AdaptersConfigV1,
        Option<PathBuf>,
    ),
    String,
> {
    let project_cfg_path =
        project_path.map(aurastitch_project::adapters::default_adapters_config_path_project);
    let cfg = if let Some(project_cfg_path) = project_cfg_path.as_ref() {
        if project_cfg_path.is_file() {
            aurastitch_project::adapters::AdaptersConfigV1::load_json(project_cfg_path)
                .map_err(|e| format!("load {}: {e:#}", project_cfg_path.display()))?
        } else {
            aurastitch_project::adapters::AdaptersConfigV1::default()
        }
    } else {
        aurastitch_project::adapters::AdaptersConfigV1::default()
    };
    Ok((cfg, project_cfg_path))
}

fn plugin_selected_by_project(
    project: Option<&aurastitch_project::AuraProjectV1>,
    kind: &str,
    plugin_id: &str,
) -> bool {
    match (project, kind) {
        (Some(project), "blend") => project.photometric.blend == plugin_id,
        (Some(project), "cpgen") => project
            .control_point_assistant
            .generator_plugin
            .as_deref()
            .is_some_and(|selected| selected == plugin_id),
        _ => false,
    }
}

fn plugin_tool_statuses(
    tool_ids: &[String],
    effective_adapters: &aurastitch_project::adapters::AdaptersConfigV1,
) -> Vec<PluginInventoryToolStatusResponse> {
    tool_ids
        .iter()
        .map(|tool_id| {
            let Some(pin) = effective_adapters.tools.get(tool_id) else {
                return PluginInventoryToolStatusResponse {
                    tool_id: tool_id.clone(),
                    configured: false,
                    executable: None,
                    executable_exists: false,
                    pinned_version: None,
                    version_args: Vec::new(),
                    reported_version: None,
                    verified: false,
                    message: Some("tool pin is not configured".to_string()),
                };
            };
            let executable_exists = pin.executable.is_file();
            let version_args = pin.version_args.clone();
            let version_result = if executable_exists {
                query_tool_version_best_effort(&pin.executable, &version_args)
            } else {
                Err("configured executable does not exist".to_string())
            };
            let (reported_version, message) = match version_result {
                Ok(version) => (Some(version), None),
                Err(message) => (None, Some(message)),
            };
            let verified = pin
                .pinned_version
                .as_deref()
                .zip(reported_version.as_deref())
                .is_some_and(|(pinned, reported)| {
                    !pinned.trim().is_empty() && reported.contains(pinned.trim())
                });
            let message = if message.is_some() {
                message
            } else if pin
                .pinned_version
                .as_deref()
                .is_none_or(|v| v.trim().is_empty())
            {
                Some("tool version is not pinned".to_string())
            } else if !verified {
                Some("reported version does not match pinned_version".to_string())
            } else {
                None
            };
            PluginInventoryToolStatusResponse {
                tool_id: tool_id.clone(),
                configured: true,
                executable: Some(pin.executable.display().to_string()),
                executable_exists,
                pinned_version: pin.pinned_version.clone(),
                version_args,
                reported_version,
                verified,
                message,
            }
        })
        .collect()
}

// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
fn inventory_item_from_descriptor(
    kind: &str,
    id: &str,
    negotiated_api_major: Option<u32>,
    supported_api_majors: Vec<u32>,
    output_version: Option<u32>,
    capabilities: Vec<String>,
    tool_ids: Vec<String>,
    selected_by_project: bool,
    effective_adapters: &aurastitch_project::adapters::AdaptersConfigV1,
    resolution_error: Option<String>,
) -> PluginInventoryItemResponse {
    let tool_statuses = plugin_tool_statuses(&tool_ids, effective_adapters);
    let available = resolution_error.is_none()
        && (tool_statuses.is_empty()
            || tool_statuses
                .iter()
                .all(|status| status.configured && status.executable_exists));
    let deterministic_ready =
        tool_statuses.is_empty() || tool_statuses.iter().all(|status| status.verified);
    let message = if let Some(error) = resolution_error {
        Some(error)
    } else {
        tool_statuses
            .iter()
            .find_map(|status| status.message.clone())
    };
    let status = if message.is_some() {
        if available {
            "warning"
        } else {
            "error"
        }
    } else {
        "ok"
    }
    .to_string();
    PluginInventoryItemResponse {
        kind: kind.to_string(),
        id: id.to_string(),
        negotiated_api_major,
        supported_api_majors,
        output_version,
        capabilities,
        tool_ids,
        available,
        status,
        message,
        deterministic_ready,
        selected_by_project,
        tool_statuses,
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn plugins_inventory(
    state: tauri::State<'_, AppState>,
) -> Result<PluginInventoryResponse, String> {
    plugins_inventory_impl(&state)
}

fn plugins_inventory_impl(state: &AppState) -> Result<PluginInventoryResponse, String> {
    let (project_path, project) = {
        let session = state
            .session
            .lock()
            .map_err(|_| "session lock poisoned".to_string())?;
        (session.project_path.clone(), Some(session.project.clone()))
    };
    let (effective_adapters, _, _) =
        load_effective_adapters_config(project_path.as_deref()).map_err(|e| e.to_string())?;
    // Registry reads only, but the UI path must not park on a job-held
    // pipeline mutex — try_lock reports the busy error instead.
    let pipeline = state
        .pipeline
        .try_lock()
        .map_err(|_| crate::services::pipeline::PIPELINE_BUSY_ERROR.to_string())?;
    let reg = &pipeline.plugins;
    let mut items: Vec<PluginInventoryItemResponse> = Vec::new();

    for id in reg.seam_ids() {
        match reg.seam_by_id_with_api(&id, aurastitch_plugins::SEAM_FINDER_API_MAJOR) {
            Ok(resolved) => {
                let d = resolved.descriptor;
                items.push(inventory_item_from_descriptor(
                    "seam",
                    d.id,
                    Some(resolved.negotiated_api_major),
                    d.supported_api_majors.to_vec(),
                    Some(d.output_version),
                    d.capabilities.iter().map(|s| s.to_string()).collect(),
                    Vec::new(),
                    plugin_selected_by_project(project.as_ref(), "seam", d.id),
                    &effective_adapters,
                    None,
                ));
            }
            Err(e) => items.push(inventory_item_from_descriptor(
                "seam",
                &id,
                None,
                Vec::new(),
                None,
                Vec::new(),
                Vec::new(),
                false,
                &effective_adapters,
                Some(e.to_string()),
            )),
        }
    }

    for id in reg.semantic_ids() {
        match reg.semantic_by_id_with_api(&id, aurastitch_plugins::SEMANTIC_MASK_API_MAJOR) {
            Ok(resolved) => {
                let d = resolved.descriptor;
                items.push(inventory_item_from_descriptor(
                    "semantic",
                    d.id,
                    Some(resolved.negotiated_api_major),
                    d.supported_api_majors.to_vec(),
                    Some(d.output_version),
                    d.capabilities.iter().map(|s| s.to_string()).collect(),
                    Vec::new(),
                    plugin_selected_by_project(project.as_ref(), "semantic", d.id),
                    &effective_adapters,
                    None,
                ));
            }
            Err(e) => items.push(inventory_item_from_descriptor(
                "semantic",
                &id,
                None,
                Vec::new(),
                None,
                Vec::new(),
                Vec::new(),
                false,
                &effective_adapters,
                Some(e.to_string()),
            )),
        }
    }

    for id in reg.blend_ids() {
        match reg.blend_by_id_with_api(&id, aurastitch_plugins::BLEND_ADAPTER_API_MAJOR) {
            Ok(resolved) => {
                let d = resolved.descriptor;
                items.push(inventory_item_from_descriptor(
                    "blend",
                    d.id,
                    Some(resolved.negotiated_api_major),
                    d.supported_api_majors.to_vec(),
                    Some(d.output_version),
                    d.capabilities.iter().map(|s| s.to_string()).collect(),
                    d.tool_ids.iter().map(|s| s.to_string()).collect(),
                    plugin_selected_by_project(project.as_ref(), "blend", d.id),
                    &effective_adapters,
                    None,
                ));
            }
            Err(e) => items.push(inventory_item_from_descriptor(
                "blend",
                &id,
                None,
                Vec::new(),
                None,
                Vec::new(),
                Vec::new(),
                plugin_selected_by_project(project.as_ref(), "blend", &id),
                &effective_adapters,
                Some(e.to_string()),
            )),
        }
    }

    for id in reg.cpgen_ids() {
        match reg.cpgen_by_id_with_api(&id, aurastitch_plugins::CP_GENERATOR_API_MAJOR) {
            Ok(resolved) => {
                let d = resolved.descriptor;
                items.push(inventory_item_from_descriptor(
                    "cpgen",
                    d.id,
                    Some(resolved.negotiated_api_major),
                    d.supported_api_majors.to_vec(),
                    Some(d.output_version),
                    d.capabilities.iter().map(|s| s.to_string()).collect(),
                    d.tool_ids.iter().map(|s| s.to_string()).collect(),
                    plugin_selected_by_project(project.as_ref(), "cpgen", d.id),
                    &effective_adapters,
                    None,
                ));
            }
            Err(e) => items.push(inventory_item_from_descriptor(
                "cpgen",
                &id,
                None,
                Vec::new(),
                None,
                Vec::new(),
                Vec::new(),
                plugin_selected_by_project(project.as_ref(), "cpgen", &id),
                &effective_adapters,
                Some(e.to_string()),
            )),
        }
    }

    items.sort_by(|a, b| (a.kind.as_str(), a.id.as_str()).cmp(&(b.kind.as_str(), b.id.as_str())));
    Ok(PluginInventoryResponse { version: 1, items })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn adapters_status(
    state: tauri::State<'_, AppState>,
) -> Result<AdaptersStatusResponse, String> {
    let project_path = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?
        .project_path
        .clone();
    let (effective_config, user_config_path, project_config_path) =
        load_effective_adapters_config(project_path.as_deref())?;
    let (project_config, _) = load_project_adapters_config(project_path.as_deref())?;
    Ok(AdaptersStatusResponse {
        version: 1,
        user_config_path: user_config_path.display().to_string(),
        project_config_path: project_config_path.map(|path| path.display().to_string()),
        project_config,
        effective_config,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn adapters_save_project_config(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    config: aurastitch_project::adapters::AdaptersConfigV1,
) -> Result<AdaptersStatusResponse, String> {
    ipc::authorize_in_window(
        "adapters_save_project_config",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let project_path = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?
        .project_path
        .clone()
        .ok_or_else(|| {
            "project must be saved before writing project adapters config".to_string()
        })?;
    config.validate().map_err(|e| format!("{e:#}"))?;
    let out_path =
        aurastitch_project::adapters::default_adapters_config_path_project(&project_path);
    config
        .save_json(&out_path)
        .map_err(|e| format!("write {}: {e:#}", out_path.display()))?;
    adapters_status(state)
}

fn resolve_external_tools_config_path() -> Result<PathBuf, String> {
    aurastitch_project::external_tools::default_external_tools_config_path()
        .map_err(|e| e.to_string())
}

fn approval_timestamp_now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "unknown".to_string())
}

fn refresh_external_editor_approval_metadata(
    editor: &mut aurastitch_project::external_tools::ExternalEditorV1,
) {
    if !editor.approved {
        editor.approved_at = None;
        editor.last_verified_version = None;
        editor.executable_sha256 = None;
        return;
    }
    if editor
        .approved_at
        .as_deref()
        .is_none_or(|v| v.trim().is_empty())
    {
        editor.approved_at = Some(approval_timestamp_now());
    }
    if editor.executable.is_file() {
        editor.executable_sha256 =
            aurastitch_project::external_tools::compute_executable_sha256_hex(&editor.executable)
                .ok();
        editor.last_verified_version = query_tool_version_best_effort(&editor.executable, &[]).ok();
    }
}

fn validate_external_editor_launch(
    editor: &aurastitch_project::external_tools::ExternalEditorV1,
) -> Result<(), String> {
    // Threat model F1 (§3.7): the desktop "open with editor" flow must enforce
    // the same invariant as the CLI/handoff path — approved, absolute existing
    // executable, a stored SHA-256 fingerprint, and the current file matching
    // it. The shared validator rejects a binary swapped after approval.
    aurastitch_project::external_tools::validate_editor_launch_approval(editor)
        .map_err(|e| e.to_string())
}

fn load_external_tools_config_or_default() -> Result<
    (
        PathBuf,
        aurastitch_project::external_tools::ExternalToolsConfigV1,
    ),
    String,
> {
    let path = resolve_external_tools_config_path()?;
    let cfg = if path.is_file() {
        aurastitch_project::external_tools::ExternalToolsConfigV1::load_json(&path)
            .map_err(|e| format!("load {}: {e:#}", path.display()))?
    } else {
        aurastitch_project::external_tools::ExternalToolsConfigV1::default()
    };
    Ok((path, cfg))
}

fn launch_path_with_editor(
    path: &Path,
    editor: Option<&aurastitch_project::external_tools::ExternalEditorV1>,
) -> Result<(), String> {
    let mut cmd = if let Some(editor) = editor {
        validate_external_editor_launch(editor)?;
        let mut cmd = std::process::Command::new(&editor.executable);
        cmd.args(&editor.args);
        cmd
    } else {
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
        }
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("explorer")
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            std::process::Command::new("xdg-open")
        }
    };
    cmd.arg(path);
    spawn_detached_command(&mut cmd)
}

fn spawn_detached_command(cmd: &mut std::process::Command) -> Result<(), String> {
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn resolve_cli_binary(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let executable_name = if cfg!(windows) {
        "aurastitch-cli.exe"
    } else {
        "aurastitch-cli"
    };

    if let Some(explicit) = std::env::var_os("AURASTITCH_CLI_BIN") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "AURASTITCH_CLI_BIN does not point to an executable file: {}",
            path.display()
        ));
    }

    let mut candidates = Vec::new();
    if let Ok(resource_dir) = app.path().resource_dir() {
        candidates.push(resource_dir.join(executable_name));
        // Tauri preserves the resource's relative directory in the bundle.
        candidates.push(resource_dir.join("gen/resources").join(executable_name));
    }
    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(parent) = current_exe.parent() {
            candidates.push(parent.join(executable_name));
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path_var).map(|dir| dir.join(executable_name)));
    }

    candidates
        .into_iter()
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| {
            format!(
                "could not locate {executable_name}; expected a bundled resource, a sibling binary, PATH entry, or AURASTITCH_CLI_BIN override"
            )
        })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn external_tools_get_config() -> Result<ExternalToolsConfigResponse, String> {
    let (config_path, data) = load_external_tools_config_or_default()?;
    Ok(ExternalToolsConfigResponse {
        version: 1,
        config_path: config_path.display().to_string(),
        data,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn external_tools_save_config(
    window: tauri::Window,
    mut config: aurastitch_project::external_tools::ExternalToolsConfigV1,
) -> Result<ExternalToolsConfigResponse, String> {
    ipc::authorize_in_window(
        "external_tools_save_config",
        ipc::CommandCapability::ExternalTools,
        window.label(),
    )?;
    for editor in &mut config.editors {
        refresh_external_editor_approval_metadata(editor);
    }
    config.validate().map_err(|e| format!("{e:#}"))?;
    let path = resolve_external_tools_config_path()?;
    config
        .save_json(&path)
        .map_err(|e| format!("write {}: {e:#}", path.display()))?;
    external_tools_get_config()
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn external_tools_open_path(
    window: tauri::Window,
    path: String,
    editor_id: Option<String>,
) -> Result<(), String> {
    ipc::authorize_in_window(
        "external_tools_open_path",
        ipc::CommandCapability::ExternalTools,
        window.label(),
    )?;
    let path = canonical_existing_local_path(&path)?;
    let (_, cfg) = load_external_tools_config_or_default()?;
    let editor = if let Some(editor_id) = editor_id.as_deref() {
        Some(
            cfg.editors
                .iter()
                .find(|editor| editor.id == editor_id)
                .ok_or_else(|| format!("unknown editor_id '{editor_id}'"))?,
        )
    } else {
        None
    };
    launch_path_with_editor(&path, editor)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn job_start_external_tools_handoff(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    preset: String,
    out_dir: Option<String>,
    no_open: bool,
    dry_run: bool,
) -> Result<String, String> {
    ipc::authorize_in_window(
        "job_start_external_tools_handoff",
        ipc::CommandCapability::ExternalTools,
        window.label(),
    )?;
    let project_path = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?
        .project_path
        .clone()
        .ok_or_else(|| {
            "project must be saved before running an external-tools preset".to_string()
        })?;
    let config_path = resolve_external_tools_config_path()?;
    if !config_path.is_file() {
        aurastitch_project::external_tools::ExternalToolsConfigV1::default()
            .save_json(&config_path)
            .map_err(|e| format!("write {}: {e:#}", config_path.display()))?;
    }
    let cli_exe = resolve_cli_binary(&app)?;

    let job_id = state
        .jobs
        .start_job(app.clone(), "external_tools_handoff", move |ctx| {
            let mut args = vec![
                "external-tools".to_string(),
                "handoff".to_string(),
                "--project".to_string(),
                project_path.display().to_string(),
                "--preset".to_string(),
                preset.clone(),
                "--config".to_string(),
                config_path.display().to_string(),
            ];
            if let Some(out_dir) = out_dir.as_ref() {
                args.push("--out-dir".to_string());
                args.push(out_dir.clone());
            }
            if no_open {
                args.push("--no-open".to_string());
            }
            if dry_run {
                args.push("--dry-run".to_string());
            }
            ctx.log_info(&format!(
                "external tools: {} {}",
                cli_exe.display(),
                args.join(" ")
            ));
            let out = std::process::Command::new(&cli_exe)
                .args(&args)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .output()
                .map_err(|e| anyhow::anyhow!("launch {}: {e}", cli_exe.display()))?;
            if !out.stderr.is_empty() {
                let stderr = String::from_utf8_lossy(&out.stderr);
                for line in stderr.lines() {
                    if !line.trim().is_empty() {
                        ctx.log_info(line);
                    }
                }
            }
            if !out.status.success() {
                anyhow::bail!(
                    "external-tools handoff failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            Ok(Some(stdout))
        });
    Ok(job_id)
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn plugins_export_inventory_snapshot(
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    out_path: String,
) -> Result<serde_json::Value, String> {
    ipc::authorize_in_window(
        "plugins_export_inventory_snapshot",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let inv = plugins_inventory_impl(&state)?;
    let out_path = paths::user_picked_save_path(&out_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let bytes = serde_json::to_vec_pretty(&inv).map_err(|e| e.to_string())?;
    std::fs::write(&out_path, bytes).map_err(|e| format!("write {}: {e}", out_path.display()))?;
    Ok(serde_json::json!({
        "version": 1,
        "out": out_path.display().to_string(),
        "items": inv.items.len(),
    }))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn roundtrip_reimport_handoff(
    window: tauri::Window,
    project_path: String,
    manifest_path: String,
    edited_path: Option<String>,
    dry_run: bool,
    apply_editor: bool,
) -> Result<serde_json::Value, String> {
    ipc::authorize_in_window(
        "roundtrip_reimport_handoff",
        ipc::CommandCapability::ExternalTools,
        window.label(),
    )?;
    let project_path = paths::user_picked_existing_file(&project_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let manifest_path = paths::user_picked_existing_file(&manifest_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let edited_path = edited_path
        .map(|p| paths::user_picked_existing_file(&p).map(|p| p.into_path_buf()))
        .transpose()
        .map_err(|e| e.to_string())?;
    let opts = aurastitch_roundtrip::handoff_roundtrip::ReimportOptions {
        dry_run,
        apply_editor,
    };
    // The reimport decodes/rewrites large edited assets — long file I/O
    // on spawn_blocking instead of a Tokio worker.
    tauri::async_runtime::spawn_blocking(move || {
        aurastitch_roundtrip::handoff_roundtrip::reimport_handoff_edit(
            &project_path,
            &manifest_path,
            edited_path.as_deref(),
            &opts,
        )
        .map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| format!("roundtrip reimport task failed: {e}"))?
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn roundtrip_reimport_layers(
    window: tauri::Window,
    project_path: String,
    layers_dir: String,
    dry_run: bool,
    apply_editor: bool,
    ingest_layers: bool,
    ingest_masks: bool,
) -> Result<serde_json::Value, String> {
    ipc::authorize_in_window(
        "roundtrip_reimport_layers",
        ipc::CommandCapability::ExternalTools,
        window.label(),
    )?;
    let project_path = paths::user_picked_existing_file(&project_path)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let layers_dir = paths::user_picked_existing_path(&layers_dir)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let opts = aurastitch_roundtrip::layers_roundtrip::ReimportOptions {
        dry_run,
        apply_editor,
        ingest_layers,
        ingest_masks,
    };
    // Same spawn_blocking treatment as the handoff reimport.
    tauri::async_runtime::spawn_blocking(move || {
        aurastitch_roundtrip::layers_roundtrip::reimport_layers_export(
            &project_path,
            &layers_dir,
            &opts,
        )
        .map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| format!("roundtrip reimport task failed: {e}"))?
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn roundtrip_layers_bridge_photoshop(
    window: tauri::Window,
    layers_dir: String,
    out_path: Option<String>,
) -> Result<serde_json::Value, String> {
    ipc::authorize_in_window(
        "roundtrip_layers_bridge_photoshop",
        ipc::CommandCapability::ExternalTools,
        window.label(),
    )?;
    let layers_dir = paths::user_picked_existing_path(&layers_dir)
        .map_err(|e| e.to_string())?
        .into_path_buf();
    let manifest = aurastitch_roundtrip::layers_bridge_photoshop::read_layers_manifest(&layers_dir)
        .map_err(|e| format!("{e:#}"))?;
    let jsx = aurastitch_roundtrip::layers_bridge_photoshop::photoshop_bridge_jsx_v1(&manifest)
        .map_err(|e| format!("{e:#}"))?;
    let out_path = out_path
        .map(|p| paths::user_picked_save_path(&p).map(|p| p.into_path_buf()))
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| {
            aurastitch_roundtrip::layers_bridge_photoshop::default_bridge_out_path(&layers_dir)
        });
    if let Some(parent) = out_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&out_path, jsx.as_bytes())
        .map_err(|e| format!("write {}: {e}", out_path.display()))?;
    Ok(serde_json::json!({
        "version": 1,
        "layers_dir": layers_dir.display().to_string(),
        "out": out_path.display().to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurastitch_project::external_tools::ExternalEditorV1;

    fn editor_fixture(
        exe: &std::path::Path,
        sha: Option<String>,
        approved: bool,
    ) -> ExternalEditorV1 {
        ExternalEditorV1 {
            id: "editor".to_string(),
            name: "Editor".to_string(),
            executable: exe.to_path_buf(),
            args: vec![],
            approved,
            approved_at: None,
            last_verified_version: None,
            executable_sha256: sha,
        }
    }

    /// Threat model F1: the desktop direct-launch path must refuse a binary
    /// swapped after approval and accept an unchanged one, mirroring the CLI
    /// invariant (`external_editor_approval_rejects_unapproved_and_changed_fingerprint`).
    #[test]
    fn validate_external_editor_launch_refuses_swapped_binary() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("editor-bin");
        std::fs::write(&exe, b"approved-payload").unwrap();

        // Approved with matching fingerprint -> launch allowed.
        let approved_sha =
            aurastitch_project::external_tools::compute_executable_sha256_hex(&exe).unwrap();
        validate_external_editor_launch(&editor_fixture(&exe, Some(approved_sha.clone()), true))
            .unwrap();

        // Binary swapped after approval -> refused, naming the mismatch.
        std::fs::write(&exe, b"swapped-payload").unwrap();
        let err = validate_external_editor_launch(&editor_fixture(&exe, Some(approved_sha), true))
            .unwrap_err();
        assert!(err.contains("fingerprint changed"), "err={err}");
        assert!(
            err.contains("editor"),
            "error should name the editor: {err}"
        );

        // Unapproved -> refused.
        let err = validate_external_editor_launch(&editor_fixture(&exe, None, false)).unwrap_err();
        assert!(err.contains("not approved"), "err={err}");

        // Approved without a stored fingerprint -> refused (re-approve first).
        let err = validate_external_editor_launch(&editor_fixture(&exe, None, true)).unwrap_err();
        assert!(
            err.contains("no stored executable fingerprint"),
            "err={err}"
        );
    }
}
