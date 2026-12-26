# Automation Hooks

AuraStitch supports opt-in pre/post stitch hooks for studio automation.

Hooks are external commands. They are *outside* AuraStitch's determinism guarantees.
If a hook edits files (including outputs), it can change results.

## Safety model

- Hooks are disabled by default.
- Hooks execute only when the runner explicitly enables them (e.g. `--hooks`).
- Hook config files have their own `enabled` switch; configs are ignored unless `enabled: true`.
- The desktop app adds a second opt-in on top: the runner-level enable fires only when Preferences has both `hooks.enabled` and `hooks.acknowledged_risks` set. Those are security-class keys that managed defaults cannot pre-set (see `docs/managed_configuration.md` and `docs/security/threat_model.md` §3.4).
- A project's `hooks.json` travels with the project folder, so it can come from anyone. The desktop app runs it only when Preferences also has `hooks.allow_project_config` ("Allow project hooks.json"), which is off by default. On the command line `--hooks` covers both the user's and the project's file: look at `<project_dir>/.aurastitch/hooks.json` before using it on a project you did not make.
- Hooks run with per-hook timeouts.
- Hooks run with a minimal, explicit environment (no inherited secrets).

## Config locations

Per-user (default):

- `$AURASTITCH_CONFIG_DIR/hooks.json`
- Or override with `$AURASTITCH_HOOKS_CONFIG`

Per-project (default):

- `<project_dir>/.aurastitch/hooks.json`

Both are optional; when both are allowed, user hooks and project hooks run together.

## Config schema (v1)

`hooks.json`:

```json
{
  "version": 1,
  "enabled": false,
  "pre": [],
  "post": []
}
```

Each hook spec:

- `id`: stable label for logging
- `executable`: executable path
- `args`: argv list (optional)
- `version_args`: argv list used for best-effort version capture in diagnostics (optional; defaults to `--version`)
- `timeout_ms`: timeout (default: 60000)
- `work_dir`: "output" (default), "project", or a path relative to the project dir
- `on_failure`: "fail_job" (default) or "warn"

## Hook context contract

AuraStitch writes a schema-versioned JSON context file and passes its path in:

- `AURASTITCH_HOOK_CONTEXT_PATH`
- `AURASTITCH_HOOK_STAGE` ("pre" or "post")

Additional env vars:

- `AURASTITCH_PROJECT_PATH`
- `AURASTITCH_OUTPUT_DIR`
- `AURASTITCH_OUTPUT_PATH`

The context JSON includes (v1): project path/dir, output paths, status ("starting"/"done"/"failed"),
and on post hooks the engine report path and output sha256 when available.

## Diagnostics

Hook execution records are written to:

- `<out_dir>/hooks/hook_events.jsonl`
- `<out_dir>/hooks/context.pre.json`
- `<out_dir>/hooks/context.post.json`
- `<out_dir>/hooks/context.<stage>.<scope>.<hook_id>.json`
- `<out_dir>/hooks/*.stdout.txt` and `*.stderr.txt`

Each event records the executable path, arguments, working directory, and a best-effort reported
tool version (or the version-query error when unavailable).

These hook artifacts are included in minimal support bundles.
