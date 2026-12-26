use std::path::{Path, PathBuf};
use std::process::Stdio;

#[cfg(unix)]
use std::os::unix::process::CommandExt as _;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use serde::Serialize;

use crate::EngineHookSettings;

const HOOK_CONTEXT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookStage {
    Pre,
    Post,
}

impl HookStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pre => "pre",
            Self::Post => "post",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HookContextV1 {
    pub version: u32,
    pub stage: String,
    pub app_version: String,
    pub timestamp: String,

    pub project_path: String,
    pub project_dir: String,
    pub output_dir: String,
    pub output_path: String,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_report_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct HookEventV1 {
    version: u32,
    stage: String,
    config_source: String,
    hook_id: String,
    executable: String,
    args: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    version_args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reported_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    version_query_error: Option<String>,
    work_dir: String,
    timeout_ms: u64,
    on_failure: String,
    context_path: String,
    stdout_path: String,
    stderr_path: String,
    started_at: String,
    finished_at: String,
    duration_ms: u64,
    outcome: String,
    exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

use aurastitch_metrics::now_rfc3339_utc_or_epoch as now_rfc3339_utc;

fn hooks_dir(out_dir: &Path) -> PathBuf {
    out_dir.join("hooks")
}

fn events_path(out_dir: &Path) -> PathBuf {
    hooks_dir(out_dir).join("hook_events.jsonl")
}

fn append_jsonl(path: &Path, v: &impl Serialize) -> anyhow::Result<()> {
    use std::io::Write as _;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    let line = serde_json::to_string(v)?;
    writeln!(f, "{}", line)?;
    Ok(())
}

fn resolve_hook_work_dir(
    selector: &str,
    project_dir: &Path,
    out_dir: &Path,
) -> anyhow::Result<PathBuf> {
    // Keywords match case-insensitively, but a relative work_dir keeps its
    // original case: lower-casing the fallback path broke case-sensitive
    // filesystems ("Scripts" resolved to "scripts" and the spawn failed).
    let trimmed = selector.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "output" | "output_dir" => Ok(out_dir.to_path_buf()),
        "project" | "project_dir" => Ok(project_dir.to_path_buf()),
        _ => {
            let rel = Path::new(trimmed);
            if rel.is_absolute()
                || rel
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                anyhow::bail!("hook work_dir must stay inside the project directory: {selector}");
            }
            Ok(project_dir.join(rel))
        }
    }
}

fn is_warn_mode(on_failure: &str) -> bool {
    on_failure.trim().eq_ignore_ascii_case("warn")
}

fn sanitize_hook_id(id: &str) -> String {
    id.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn apply_minimal_env(cmd: &mut std::process::Command) {
    cmd.env_clear();
    if let Ok(path) = std::env::var("PATH") {
        cmd.env("PATH", path);
    }
    if let Ok(tmp) = std::env::var("TMPDIR") {
        cmd.env("TMPDIR", tmp);
    }
    if let Ok(tmp) = std::env::var("TEMP") {
        cmd.env("TEMP", tmp);
    }
    if let Ok(tmp) = std::env::var("TMP") {
        cmd.env("TMP", tmp);
    }
}

fn query_hook_version(
    hook: &aurastitch_project::hooks::HookSpecV1,
    work_dir: &Path,
) -> (Vec<String>, Option<String>, Option<String>) {
    let version_args = if hook.version_args.is_empty() {
        vec!["--version".to_string()]
    } else {
        hook.version_args.clone()
    };
    let timeout = Duration::from_millis(hook.timeout_ms.clamp(1, 5_000));

    let mut cmd = std::process::Command::new(&hook.executable);
    cmd.args(&version_args);
    cmd.current_dir(work_dir);
    apply_minimal_env(&mut cmd);

    // The shared runner drains piped stdout/stderr while polling, so a
    // `--version` printing more than the pipe buffer cannot deadlock here.
    let out = match aurastitch_plugins::run_with_output_timeout(&mut cmd, timeout, "version query")
    {
        Ok(out) => out,
        Err(e) => return (version_args, None, Some(format!("{e:#}"))),
    };

    if !out.status.success() {
        return (
            version_args,
            None,
            Some(format!(
                "version query exited with status {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            )),
        );
    }
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let reported = if stdout.is_empty() {
        String::from_utf8_lossy(&out.stderr).trim().to_string()
    } else {
        stdout
    };
    if reported.is_empty() {
        (
            version_args,
            None,
            Some("version query returned no output".to_string()),
        )
    } else {
        (version_args, Some(reported), None)
    }
}

pub struct LoadedHooks {
    pub user: Option<(PathBuf, aurastitch_project::hooks::HooksConfigV1)>,
    pub project: Option<(PathBuf, aurastitch_project::hooks::HooksConfigV1)>,
}

impl LoadedHooks {
    pub fn has_any_enabled_hooks_for(&self, stage: HookStage) -> bool {
        let mut any = false;
        for cfg in [self.user.as_ref(), self.project.as_ref()]
            .into_iter()
            .flatten()
        {
            if !cfg.1.enabled {
                continue;
            }
            any |= match stage {
                HookStage::Pre => !cfg.1.pre.is_empty(),
                HookStage::Post => !cfg.1.post.is_empty(),
            };
        }
        any
    }
}

pub fn load_hooks_for_job(
    hook_settings: &EngineHookSettings,
    project_path: &Path,
) -> anyhow::Result<LoadedHooks> {
    let mut out = LoadedHooks {
        user: None,
        project: None,
    };
    if !hook_settings.enabled {
        return Ok(out);
    }

    if hook_settings.allow_user_config {
        let user_path = hook_settings
            .user_config_path
            .clone()
            .unwrap_or(aurastitch_project::hooks::default_user_hooks_config_path()?);
        if user_path.is_file() {
            let cfg = aurastitch_project::hooks::HooksConfigV1::load_json(&user_path)
                .with_context(|| {
                    format!(
                        "E_HOOK_CONFIG_INVALID: user hooks config {}",
                        user_path.display()
                    )
                })?;
            out.user = Some((user_path, cfg));
        }
    }

    if hook_settings.allow_project_config {
        let project_path_cfg = hook_settings
            .project_config_path
            .clone()
            .unwrap_or(aurastitch_project::hooks::default_project_hooks_config_path(project_path));
        if project_path_cfg.is_file() {
            let cfg = aurastitch_project::hooks::HooksConfigV1::load_json(&project_path_cfg)
                .with_context(|| {
                    format!(
                        "E_HOOK_CONFIG_INVALID: project hooks config {}",
                        project_path_cfg.display()
                    )
                })?;
            out.project = Some((project_path_cfg, cfg));
        }
    }

    Ok(out)
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
pub fn run_hook_stage(
    loaded: &LoadedHooks,
    stage: HookStage,
    project_path: &Path,
    out_dir: &Path,
    output_path: &Path,
    engine_report_path: Option<&Path>,
    output_sha256: Option<&str>,
    status: Option<&str>,
    error: Option<&str>,
) -> anyhow::Result<()> {
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let ctx = HookContextV1 {
        version: HOOK_CONTEXT_VERSION,
        stage: stage.as_str().to_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        timestamp: now_rfc3339_utc(),
        project_path: project_path.display().to_string(),
        project_dir: project_dir.display().to_string(),
        output_dir: out_dir.display().to_string(),
        output_path: output_path.display().to_string(),
        status: status.map(|s| s.to_string()),
        error: error.map(|s| s.to_string()),
        engine_report_path: engine_report_path.map(|p| p.display().to_string()),
        output_sha256: output_sha256.map(|s| s.to_string()),
    };

    let hooks_dir = hooks_dir(out_dir);
    std::fs::create_dir_all(&hooks_dir)
        .with_context(|| format!("create {}", hooks_dir.display()))?;
    let ctx_bytes = serde_json::to_vec_pretty(&ctx)?;
    let ctx_path = hooks_dir.join(format!("context.{}.json", stage.as_str()));
    std::fs::write(&ctx_path, &ctx_bytes)
        .with_context(|| format!("write {}", ctx_path.display()))?;

    let mut any_errors: Vec<anyhow::Error> = Vec::new();

    let run_one =
        |source: &str, hook: &aurastitch_project::hooks::HookSpecV1| -> anyhow::Result<()> {
            let timeout = Duration::from_millis(hook.timeout_ms.max(1));
            let work_dir = resolve_hook_work_dir(&hook.work_dir, project_dir, out_dir)?;
            let started_at = now_rfc3339_utc();
            let safe_id = sanitize_hook_id(&hook.id);
            let hook_ctx_path = hooks_dir.join(format!(
                "context.{}.{}.{}.json",
                stage.as_str(),
                source,
                safe_id
            ));
            let stdout_path = hooks_dir.join(format!(
                "{}.{}.{}.stdout.txt",
                stage.as_str(),
                source,
                safe_id
            ));
            let stderr_path = hooks_dir.join(format!(
                "{}.{}.{}.stderr.txt",
                stage.as_str(),
                source,
                safe_id
            ));
            let mut outcome = "ok".to_string();
            let mut exit_code: Option<i32> = None;
            let mut error: Option<anyhow::Error> = None;

            let (version_args, reported_version, version_query_error) =
                query_hook_version(hook, &work_dir);
            let t0 = Instant::now();

            if let Err(e) = std::fs::write(&hook_ctx_path, &ctx_bytes)
                .with_context(|| format!("write {}", hook_ctx_path.display()))
            {
                outcome = "setup_failed".to_string();
                error = Some(e);
            }

            if error.is_none() {
                match std::fs::File::create(&stdout_path)
                    .with_context(|| format!("create {}", stdout_path.display()))
                {
                    Ok(stdout_f) => match std::fs::File::create(&stderr_path)
                        .with_context(|| format!("create {}", stderr_path.display()))
                    {
                        Ok(stderr_f) => {
                            // Execute with an explicit environment contract: clear inherited env and set
                            // only a small allowlist plus hook context vars.
                            let mut cmd = std::process::Command::new(&hook.executable);
                            cmd.args(&hook.args);
                            cmd.current_dir(&work_dir);
                            apply_minimal_env(&mut cmd);
                            cmd.env("AURASTITCH_HOOK_CONTEXT_PATH", &hook_ctx_path);
                            cmd.env("AURASTITCH_HOOK_STAGE", stage.as_str());
                            cmd.env(
                                "AURASTITCH_HOOK_CONTEXT_VERSION",
                                format!("{}", HOOK_CONTEXT_VERSION),
                            );
                            cmd.env("AURASTITCH_PROJECT_PATH", project_path);
                            cmd.env("AURASTITCH_OUTPUT_DIR", out_dir);
                            cmd.env("AURASTITCH_OUTPUT_PATH", output_path);
                            cmd.stdout(Stdio::from(stdout_f));
                            cmd.stderr(Stdio::from(stderr_f));
                            // Own process group so a timeout can kill the
                            // whole tree — hooks routinely spawn children
                            // (sleep, curl, …) that must not outlive the kill.
                            #[cfg(unix)]
                            cmd.process_group(0);

                            match cmd.spawn().with_context(|| {
                                format!(
                                    "E_HOOK_SPAWN_FAILED: spawn hook id='{}' exe={} (work_dir={})",
                                    hook.id,
                                    hook.executable.display(),
                                    work_dir.display()
                                )
                            }) {
                                Ok(mut child) => loop {
                                    if let Some(status) = child.try_wait()? {
                                        exit_code = status.code();
                                        if !status.success() {
                                            outcome = "failed".to_string();
                                        }
                                        break;
                                    }
                                    if t0.elapsed() >= timeout {
                                        kill_hook_process_tree(&mut child);
                                        let _ = child.wait();
                                        outcome = "timeout".to_string();
                                        break;
                                    }
                                    std::thread::sleep(Duration::from_millis(20));
                                },
                                Err(e) => {
                                    outcome = "spawn_failed".to_string();
                                    error = Some(e);
                                }
                            }
                        }
                        Err(e) => {
                            outcome = "setup_failed".to_string();
                            error = Some(e);
                        }
                    },
                    Err(e) => {
                        outcome = "setup_failed".to_string();
                        error = Some(e);
                    }
                }
            }

            if error.is_none() && outcome != "ok" {
                let msg = if outcome == "timeout" {
                    format!(
                        "E_HOOK_TIMEOUT: hook id='{}' exceeded timeout_ms={} (see {})",
                        hook.id,
                        hook.timeout_ms,
                        stderr_path.display()
                    )
                } else {
                    format!(
                        "E_HOOK_FAILED: hook id='{}' exit_code={:?} (see {})",
                        hook.id,
                        exit_code,
                        stderr_path.display()
                    )
                };
                error = Some(anyhow::anyhow!(msg));
            }

            let finished_at = now_rfc3339_utc();
            let duration_ms = t0.elapsed().as_millis() as u64;
            append_jsonl(
                &events_path(out_dir),
                &HookEventV1 {
                    version: 1,
                    stage: stage.as_str().to_string(),
                    config_source: source.to_string(),
                    hook_id: hook.id.clone(),
                    executable: hook.executable.display().to_string(),
                    args: hook.args.clone(),
                    version_args,
                    reported_version,
                    version_query_error,
                    work_dir: work_dir.display().to_string(),
                    timeout_ms: hook.timeout_ms,
                    on_failure: hook.on_failure.clone(),
                    context_path: hook_ctx_path.display().to_string(),
                    stdout_path: stdout_path.display().to_string(),
                    stderr_path: stderr_path.display().to_string(),
                    started_at,
                    finished_at,
                    duration_ms,
                    outcome: outcome.clone(),
                    exit_code,
                    error: error.as_ref().map(|e| format!("{e:#}")),
                },
            )?;

            if error.is_none() {
                tracing::info!(
                    hook_id = hook.id,
                    stage = stage.as_str(),
                    source,
                    duration_ms,
                    "hook succeeded"
                );
                return Ok(());
            }
            let err = error.expect("hook error should be present when outcome is not ok");
            if is_warn_mode(&hook.on_failure) {
                tracing::warn!(hook_id = hook.id, stage = stage.as_str(), source, "{err:#}");
                Ok(())
            } else {
                Err(err)
            }
        };

    // Stable ordering: user pre -> project pre; project post -> user post.
    // Rationale: project-specific hooks are usually closer to the job lifecycle.
    let order: Vec<(&'static str, &aurastitch_project::hooks::HooksConfigV1)> = match stage {
        HookStage::Pre => {
            let mut v = Vec::new();
            if let Some((_, cfg)) = loaded.user.as_ref().filter(|(_, c)| c.enabled) {
                v.push(("user", cfg));
            }
            if let Some((_, cfg)) = loaded.project.as_ref().filter(|(_, c)| c.enabled) {
                v.push(("project", cfg));
            }
            v
        }
        HookStage::Post => {
            let mut v = Vec::new();
            if let Some((_, cfg)) = loaded.project.as_ref().filter(|(_, c)| c.enabled) {
                v.push(("project", cfg));
            }
            if let Some((_, cfg)) = loaded.user.as_ref().filter(|(_, c)| c.enabled) {
                v.push(("user", cfg));
            }
            v
        }
    };

    for (source, cfg) in order {
        let hooks = match stage {
            HookStage::Pre => cfg.pre.as_slice(),
            HookStage::Post => cfg.post.as_slice(),
        };
        for hook in hooks {
            if let Err(e) = run_one(source, hook) {
                any_errors.push(e);
            }
        }
    }

    if any_errors.is_empty() {
        Ok(())
    } else {
        // Return the first error; details are logged and recorded in hook_events.jsonl.
        Err(any_errors.remove(0))
    }
}

/// Kill a timed-out hook and, on unix, its whole process group (the hook was
/// spawned with `process_group(0)`), so scripts that spawned their own
/// children don't leave them running past the timeout.
fn kill_hook_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        // Safety: `kill` with a negative pid only signals the target process
        // group; the child was spawned with `process_group(0)`, so that group
        // is private to this hook run.
        unsafe {
            let _ = libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn write_executable(path: &Path, script: &str) {
        std::fs::write(path, script).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn hook_version_query_times_out_and_env_is_minimal() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("project.json");
        let out_dir = dir.path().join("out");
        std::fs::create_dir_all(&out_dir).unwrap();
        std::fs::write(&project_path, b"{}").unwrap();
        let hook_path = dir.path().join("hook.sh");
        write_executable(
            &hook_path,
            "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then sleep 2; echo late; exit 0; fi\n\
env | sort > \"$AURASTITCH_OUTPUT_DIR/env.txt\"\n\
exit 0\n",
        );
        std::env::set_var("AURASTITCH_SECRET_TOKEN", "must-not-leak");

        let cfg = aurastitch_project::hooks::HooksConfigV1 {
            version: 1,
            enabled: true,
            pre: vec![aurastitch_project::hooks::HookSpecV1 {
                id: "slow-version".to_string(),
                executable: hook_path,
                args: vec![],
                version_args: vec!["--version".to_string()],
                // Budgets sized with >=4x margin on both sides so the test
                // asserts semantics, not machine spawn latency: the probe
                // (sleep 2) must blow the 500ms version timeout, and the body
                // (three shell spawns, ~60-100ms worst case observed) must
                // comfortably fit it.
                timeout_ms: 500,
                work_dir: "output".to_string(),
                on_failure: "fail_job".to_string(),
            }],
            post: vec![],
        };
        let loaded = LoadedHooks {
            user: Some((dir.path().join("hooks.json"), cfg)),
            project: None,
        };

        run_hook_stage(
            &loaded,
            HookStage::Pre,
            &project_path,
            &out_dir,
            &out_dir.join("out.png"),
            None,
            None,
            None,
            None,
        )
        .unwrap();

        std::env::remove_var("AURASTITCH_SECRET_TOKEN");
        let events = std::fs::read_to_string(events_path(&out_dir)).unwrap();
        assert!(events.contains("version query timed out"), "{events}");
        let env = std::fs::read_to_string(out_dir.join("env.txt")).unwrap();
        assert!(!env.contains("AURASTITCH_SECRET_TOKEN"), "{env}");
        assert!(env.contains("AURASTITCH_HOOK_CONTEXT_PATH="), "{env}");
    }

    #[test]
    #[cfg(unix)]
    fn hook_version_query_drains_large_stdout_without_deadlock() {
        let dir = tempfile::tempdir().unwrap();
        let hook_path = dir.path().join("hook.sh");
        write_executable(
            &hook_path,
            "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then head -c 262144 /dev/zero | tr '\\0' 'v'; echo; exit 0; fi\n\
exit 0\n",
        );
        let hook = aurastitch_project::hooks::HookSpecV1 {
            id: "chatty-version".to_string(),
            executable: hook_path,
            args: vec![],
            version_args: vec!["--version".to_string()],
            timeout_ms: 5_000,
            work_dir: "output".to_string(),
            on_failure: "fail_job".to_string(),
        };
        let (version_args, reported, error) = query_hook_version(&hook, dir.path());
        assert_eq!(version_args, vec!["--version".to_string()]);
        assert!(error.is_none(), "unexpected error: {error:?}");
        let reported = reported.expect("expected a reported version");
        assert_eq!(reported.len(), 262144);
    }

    #[test]
    fn hook_work_dir_rejects_project_escape() {
        let project = Path::new("/tmp/project");
        let out = Path::new("/tmp/out");
        assert!(resolve_hook_work_dir("../outside", project, out).is_err());
        assert!(resolve_hook_work_dir("/tmp", project, out).is_err());
        assert_eq!(
            resolve_hook_work_dir("hooks", project, out).unwrap(),
            project.join("hooks")
        );
    }

    #[test]
    fn hook_work_dir_keyword_matching_is_case_insensitive_but_paths_keep_case() {
        let project = Path::new("/tmp/project");
        let out = Path::new("/tmp/out");
        // Keyword aliases are case-insensitive…
        assert_eq!(resolve_hook_work_dir("OUTPUT", project, out).unwrap(), out);
        assert_eq!(
            resolve_hook_work_dir("  Project_Dir  ", project, out).unwrap(),
            project
        );
        // …while a relative directory keeps its authored case (case-sensitive
        // filesystems must not see a silently lower-cased path).
        assert_eq!(
            resolve_hook_work_dir("Scripts", project, out).unwrap(),
            project.join("Scripts")
        );
        assert_ne!(
            resolve_hook_work_dir("Scripts", project, out).unwrap(),
            project.join("scripts")
        );
    }
}
