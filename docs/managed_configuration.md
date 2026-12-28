# Managed configuration

AuraStitch supports studio / fleet deployments by layering configuration sources:

Precedence (lowest to highest):

- Managed defaults (global)
- User preferences
- Per-project overrides (where supported, e.g. `.aurastitch/*.json` configs)

This document describes the managed-defaults layer: application preferences plus template directories.

## Global managed config directory

AuraStitch resolves a *global managed config directory* in this order:

1. `AURASTITCH_GLOBAL_CONFIG_DIR` (when set)
2. Platform default

Platform defaults:

- Linux: `/etc/aurastitch`
- macOS: `/Library/Application Support/AuraStitch`
- Windows: `%ProgramData%\AuraStitch` (typically `C:\ProgramData\AuraStitch`)

## Managed defaults file

If present, AuraStitch reads managed defaults from:

- `<global_config_dir>/managed_defaults.json`

Missing/unreadable/invalid managed defaults are ignored (best-effort) and the app falls back to
normal defaults.

### Schema (v1)

`managed_defaults.json`:

```json
{
  "version": 1,
  "preferences": {
    "language": "en",
    "gpu_default": "if_available",
    "cache_max_mb": 2048,
    "cache_dir": null,
    "scratch_dir": null
  },
  "template_dirs": [
    "templates",
    "/mnt/studio/aurastitch/templates"
  ]
}
```

Notes:

- `preferences` is a JSON object overlay; only the keys you include are managed.
- `template_dirs` entries may be absolute or relative. Relative paths are resolved against the
  global config directory.
- **Security-class keys are excluded**: managed defaults cannot pre-set
  `hooks.enabled`, `hooks.acknowledged_risks`, `hooks.allow_project_config`, or
  `updates.auto_check` — these are stripped at the single load choke point, never persist as user-override
  ghosts, and the Preferences UI shows them as `default` (threat model F6;
  see `docs/security/threat_model.md`). A machine-level config writer cannot
  pre-acknowledge hook risks or enable update checks fleet-wide.

## User preferences storage

User preferences remain editable and are stored in the user config directory (`settings.json`).
When managed defaults are in use, AuraStitch persists only *explicit user overrides* (so managed
updates continue to apply to any preference the user has not overridden).

## Diagnostics

CLI:

```bash
aurastitch-cli config show
aurastitch-cli config show --json
```

The output includes:

- resolved user config directory
- resolved global config directory
- managed defaults search paths + which file was used
- any managed defaults warnings (invalid JSON, permission issues, etc.)

Desktop UI:

- The Preferences sidebar shows a managed banner when any preference is admin-provided.
- The banner also shows the resolved managed-defaults path and any loader warnings so fleet issues are visible without opening the CLI.

## Deployment recipes

### Linux (system-wide)

```bash
sudo mkdir -p /etc/aurastitch
sudo tee /etc/aurastitch/managed_defaults.json >/dev/null <<'EOF'
{
  "version": 1,
  "preferences": {
    "cache_max_mb": 4096,
    "gpu_default": "if_available"
  },
  "template_dirs": ["templates"]
}
EOF
sudo mkdir -p /etc/aurastitch/templates
```

### macOS (system-wide)

```bash
sudo mkdir -p "/Library/Application Support/AuraStitch"
sudo nano "/Library/Application Support/AuraStitch/managed_defaults.json"
```

### Windows (system-wide)

- Create `%ProgramData%\AuraStitch\managed_defaults.json`.
- Optionally set `AURASTITCH_GLOBAL_CONFIG_DIR` via Group Policy / environment management tools
  if you need a non-default location.

### Network/shared managed config

Point `AURASTITCH_GLOBAL_CONFIG_DIR` at a read-only shared directory and deploy
`managed_defaults.json` there.
