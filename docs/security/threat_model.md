# Panobella desktop threat model

This document describes what the desktop app (`crates/panobella-tauri/`) and
the process surfaces it reaches treat as untrusted, what enforces each
boundary today, and what remains out of scope. Closed findings and past
revisions live in the git history.

---

## 1. Assets and trust boundaries

| Asset | Primary risk | Primary defender |
| --- | --- | --- |
| **User files — deletion** | Auto-pruning caches or scratch dirs deletes user or project data | Typed path provenance (`AutoDeletableMarker`, §3.2) |
| **User files — content** | Overwriting files via save, export or metadata commands | IPC classification and grants (§3.1), dialog path checks (§3.3) |
| **Project confidentiality** | Support bundles and crash reports carry paths, GPS or editing data off the machine | Local-first defaults, bundle redaction (§5.1) |
| **Process integrity** | Launching hooks, editors, adapters, OS handlers or the CLI runs code with user privileges | Opt-ins (§3.4), editor SHA-256 fingerprints (§3.7), adapter pins (§3.6), URL allowlist (§3.8) |
| **Update supply chain** | Replacing the app with tampered bits | Homebrew checksums and build attestations; no built-in updater (§3.9) |

Trust boundaries:

- **Renderer ↔ Rust core (IPC).** The webview is treated as untrusted by
  policy: actions go through `invoke()` into the IPC policy layer (§3.1). This
  is damage limitation, not a sandbox (§4.1).
- **App ↔ external tools.** Hooks, editors and adapters run with the user's
  privileges. Controls are consent and identity checks, not containment.
- **App ↔ project directories.** Project-scoped `.panobella/hooks.json` and
  `.panobella/adapters.json` are untrusted input (§3.4, §3.6).
- **App ↔ received files.** Images, RAW files, ICC/OCIO files and export
  manifests may come from anyone; sizes, offsets and paths are checked (§3.11,
  §5.3).
- **Library ↔ C ABI caller.** Stale handles and double frees must fail cleanly
  (§3.12).
- **Machine-level config.** `managed_defaults.json` under the global config
  directory is trusted administrative input for non-security defaults (§3.10).
- **Network.** The app is local-first, contacts no server by itself, and has
  no updater (§3.9). The webview serves local assets under a CSP (§4.1).

---

## 2. Threat model summary

In scope:

- **T1 Renderer compromise** (XSS, hostile content reaching the renderer,
  compromised frontend dependency): damage limitation via IPC classification,
  grants and path intake checks (§4.1).
- **T2 Accidental data destruction** by cache pruning or scratch cleanup (§3.2).
- **T3 Hostile project directory** trying to run code on open/render or pull
  unrelated files into a project (§3.4, §3.6, §5.3).
- **T4 Supply-chain swap** of an approved external editor or adapter tool
  (§3.6, §3.7).
- **T5 Silent network egress or forced updates** (§3.9).
- **T6 Unintended disclosure** when sharing diagnostics (§5.1).
- **T7 Malformed or hostile media files** causing crashes or runaway memory
  use (§3.11).

Out of scope: malware already running as the user, memory corruption in native
dependencies, social engineering, and physical access (§4.2).

---

## 3. Controls

### 3.1 IPC commands and per-window grants

**Files:** `crates/panobella-tauri/src-tauri/src/ipc.rs`,
`src/app_runtime.rs`, `src/commands/grants.rs`.

Every command registered in `generate_handler!` must appear in exactly one of:

- `POLICIES` — assigns a `CommandCapability`, `CommandRisk`, and
  `requires_user_path`. Command bodies call
  `ipc::authorize(_in_window)(name, capability)`, which checks the capability
  tag and consults the grant store for `ProcessLaunch`, `ExternalAutomation`,
  and `FilesystemMutation`.
- `SAFE_NO_POLICY_COMMANDS` — read-only calls or undoable in-memory edits.

`WindowGrants` keeps one grant store per window label. Unknown windows fail
closed; only `main` receives `BASELINE_GRANTED_CAPABILITIES`. Non-main grants
persist in `settings.json`, and loading a snapshot never alters `main`.

**Limitations:**
- `authorize` is a manual first statement, not a wrapper.
- `grants_grant` is classified `ProjectMutation` and never consults the grant
  store, so per-window grants defend against accidents, not a compromised
  renderer.
- `requires_user_path` is enforced at runtime only for content-read-back
  commands (§3.3).
- `cache_check` has no runtime `authorize` call by design.

### 3.2 Typed path provenance

**Files:** `crates/panobella-paths/src/lib.rs`,
`crates/panobella-tauri/src-tauri/src/paths.rs`.

`ProvenancePath<P>` tags paths as `UserPicked`, `ProjectOwned`, `AppCache`, or
`AppScratch`. `AutoDeletableMarker` is implemented only for `AppCache` and
`AppScratch`, so passing user or project paths to `safe_remove_*` is a compile
error. `user_picked_*` constructors reject URL-like strings, check existence
(or parent existence for save targets), and canonicalize.

**Limitations:** untyped `std::fs::remove_*` calls and `into_path_buf()`
escape the type check. `UserPicked` validates path shape, not user consent.

### 3.3 Dialog path intake and reads

**Files:** `crates/panobella-tauri/src-tauri/src/dialog_picks.rs`,
`src/commands/dialogs_system.rs`.

The three native file dialogs stamp returned paths into a per-window session
registry. `read_text_file` and `batch_builder_manifest_read` refuse paths not
stamped for that window, reject non-regular files, and cap reads at 8 MiB.

**Limitations:** other read-shaped commands keep their own controls rather
than checking `dialog_picks`. `open_path` accepts any existing path.

### 3.4 Hooks

**Files:** `crates/panobella-project/src/hooks.rs`,
`crates/panobella-engine/src/hooks.rs`,
`crates/panobella-tauri/src-tauri/src/services/hooks.rs`.

Running hooks in the desktop app requires two switches:

1. `enabled: true` in `hooks.json` (default `false`).
2. `hooks.enabled && hooks.acknowledged_risks` in user preferences (both
   default `false`).

Project-scoped `<project>/.panobella/hooks.json` requires a third switch,
`hooks.allow_project_config` (default `false`), which managed defaults cannot
enable.

Inside the runner, child environments are stripped to `PATH`, `TMPDIR`, and
explicit `PANOBELLA_*` variables; `work_dir` cannot escape the project folder;
hooks run in their own process group with kill-on-timeout; and each run logs
executable, args, probed `--version`, outcome and exit code to
`hooks/hook_events.jsonl`.

**Limitations:** hooks are arbitrary commands with no hash pinning or
per-hook approval. On the CLI, `--hooks` covers both user and project files
for that run, so read untrusted project hook files before passing `--hooks`.

### 3.5 In-memory output cap

**File:** `crates/panobella-tauri/src-tauri/src/commands/jobs.rs`.

Wide-depth formats (EXR f32, 16-bit PNG/JXL/TIFF) render in memory. Before
rendering, `width * height * bytes_per_px` is checked against
`IN_MEMORY_OUTPUT_CAP_BYTES` (8 GiB), pointing larger requests to the 8-bit
out-of-core path. The cap is fixed and does not query available RAM.

### 3.6 Adapter pins

**Files:** `crates/panobella-project/src/adapters.rs`,
`crates/panobella-plugins/src/lib.rs`,
`crates/panobella-pipeline/src/lib.rs`.

`load_effective_adapters` is the only place user and project `adapters.json`
files combine. The user file defines executables, arguments and pins; the
project file can only tighten a version requirement or set
`allow_nondeterministic: false`. Invalid files fail loudly. Before launch, the
tool's reported version is checked token-wise against the pin under a timeout
and reduced environment.

**Limitations:** version strings are self-reported, not executable hashes.

### 3.7 External editors

**Files:** `crates/panobella-project/src/external_tools.rs`,
`crates/panobella-cli/src/util.rs`,
`crates/panobella-tauri/src-tauri/src/commands/integrations.rs`.

CLI launches, handoffs, and direct desktop launches all call the shared
`validate_editor_launch_approval`: the editor must be approved, exist at an
absolute path, have a stored `executable_sha256`, and match the current file's
SHA-256. A changed binary is rejected until revoked and re-approved.

### 3.8 OS-open commands

**File:** `crates/panobella-tauri/src-tauri/src/commands/dialogs_system.rs`.

`open_external` allows only `http`, `https`, and `mailto` URLs with a host and
no control characters. `open_path` and `open_containing_folder` require
canonical existing local paths. All three are `ProcessLaunch` / `OpenExternal`
(baseline-granted on `main`).

### 3.9 Updates

The app has no built-in updater. Updates arrive via Homebrew (with pinned
checksums) or manual downloads. Release artifacts carry GitHub build
attestations.

**Limitations:** the macOS app is not notarized; the Homebrew cask clears the
download quarantine attribute, so users trust the tap and release directly.

### 3.10 Global config search path

**Files:** `crates/panobella-project/src/managed_config.rs`,
`crates/panobella-tauri/src-tauri/src/settings.rs`.

`managed_defaults.json` is loaded from `$PANOBELLA_GLOBAL_CONFIG_DIR` or the
OS global config directory and merged underneath user preferences. Invalid
files warn and are ignored. Security-class keys (`hooks.enabled`,
`hooks.acknowledged_risks`, `hooks.allow_project_config`) are stripped before
merging so a machine-level writer cannot enable hooks.

### 3.11 Received files

**File:** `crates/panobella-core/src/input_guard.rs` and its callers in core
and project crates.

- Whole-file reads of project assets accept ordinary files only (no pipes or
  devices). Configs, projects, ICC profiles and OCIO configs are capped at
  1 GiB.
- JPEG 2000 and JPEG XL headers are checked against file length before
  decoding, and JPEG XL receives a matching decoder memory limit.
- DNG sensor buffers are checked against file length before allocation.
- Other raster formats keep the `image` crate's 512 MiB limit.
- File offsets and lengths use checked arithmetic (`slice_at`).

**Limitations:** non-DNG RAW formats are sized by `rawloader` (dimensions
checked, not against file length). Compressed JPEG XL metadata boxes are
expanded without an explicit limit of ours. Decoding runs in-process without
a sandbox.

### 3.12 C ABI handles

**File:** `crates/panobella-cabi/src/lib.rs`.

`as_project_t` handle slots are never freed; `as_project_free` removes the
project under a lock, and calls clone a reference under the same lock. Using a
freed handle or double-freeing returns an error instead of undefined behavior.
Invalid pointers and double-freed strings remain undefined behavior as
documented in the header.

---

## 4. Non-goals and residual risks

### 4.1 Renderer compromise beyond the policy layer

The IPC layer is policy, not containment. A compromised `main` renderer can:

- Grant itself any capability via `grants_grant` (§3.1).
- Read dialog-picked files via `read_text_file` (§3.3).
- Read files under `$HOME/**` and `$TEMP/**` via the **asset protocol**, which
  sits outside IPC. The standalone viewer needs the static scope for
  drag-and-drop and recent opens; launch targets widen only as needed
  (`viewer_asset_scope_grants`: directory → dir, JSON manifest → file +
  parent, raster → file only).
- Invoke any `ProjectMutation`, `FilesystemMutation` (with baseline grants),
  or `SAFE_NO_POLICY_COMMANDS` command.

Mitigating context: the renderer loads only local static assets, and
`tauri.conf.json` configures a CSP (verified in Chromium; native WKWebView
smoke-check remains an open item).

### 4.2 Other out-of-scope threats

- **Peer processes running as the user** can modify the app, settings, hooks,
  and caches.
- **Native memory corruption** in dependencies or `unsafe` blocks. Twelve
  crates forbid `unsafe`; our remaining `unsafe` code is in `panobella-cabi`,
  C/system bindings (OpenJPEG, macOS HEIF, disk-space query, macOS lifecycle
  and sleep inhibition), process-group/signal helpers, self-written memory
  maps (`tiled_output.rs`, `deepzoom.rs`), and GPU shader casts.
- **Dependency supply chain.** `cargo deny` checks advisories, licences and
  sources, and `rust-toolchain.toml` pins Rust, but dependencies are not
  manually audited.
- **Social engineering** of consent dialogs.
- **Direct CLI invocation.** Any local process can run `panobella-cli` with
  arbitrary flags; the desktop wrapper passes fixed arguments.

---

## 5. Data flows

### 5.1 Support bundles

Built in `crates/panobella-cli/` using shared redaction helpers in
`crates/panobella-diagnostics/src/redact.rs`:

- **Hook records** are redacted for path keys (collapsed to basenames) and
  secret-like values (`secret`, `token`, `password`, `api_key`).
- **Crash reports** have paths in backtraces, locations and messages collapsed
  to basenames automatically.
- **`project.json`** is kept verbatim in failure-path minimal bundles so
  bugs remain reproducible; `support-bundle --redact-paths` basenames asset,
  mask, seam-constraint, patch and lens-profile paths and drops `metadata.gps`.
- **Logs and JSON reports** are included as-is.

Before sharing a bundle, check `project.json` (or run with `--redact-paths`),
logs, JSON reports, and crash panic messages for anything you do not want to
publish.

### 5.2 Hook execution

Preferences gate → `load_hooks_for_job` → per-hook `--version` probe → pre →
render → post, writing `context.*.json` and `hook_events.jsonl`. Timeouts kill
the process group.

### 5.3 External editor round-trips

Handoff and `export-layers` write into project-adjacent folders. Returning
data is treated as untrusted: manifest paths for layers, masks and bridges must
be relative without `..` and may not escape their folder through symlinks. The
Photoshop bridge command only writes a JSX script with escaped string literals.

---

## 6. Verification tests

| Primitive | Key tests |
| --- | --- |
| IPC classification & grants | `crates/panobella-tauri/src-tauri/src/ipc.rs` (`every_ipc_command_is_classified`, `every_tauri_command_attribute_is_classified`, `every_policy_has_matching_authorize_call_in_shell_source`, `every_capability_matrix_revoked_then_granted_in_non_main_window`, `apply_snapshot_cannot_alter_main_baseline`) |
| Path provenance | `crates/panobella-paths/src/lib.rs` (`auto_deletable_marker_impl_matrix`); `crates/panobella-tauri/src-tauri/src/paths.rs` |
| Dialog reads & URLs | `crates/panobella-tauri/src-tauri/src/commands/dialogs_system.rs` (`read_text_file_*`, `external_url_validation_allows_only_safe_schemes`); `src/commands/batch.rs` |
| Hooks | `crates/panobella-engine/tests/hooks_integration.rs`; `crates/panobella-engine/src/hooks.rs`; `crates/panobella-tauri/src-tauri/src/services/hooks.rs` |
| Adapter pins | `crates/panobella-project/src/adapters.rs`; `crates/panobella-pipeline/src/tests/adapters.rs`; `crates/panobella-plugins/src/lib.rs` |
| External editor fingerprint | `crates/panobella-project/src/external_tools.rs`; `crates/panobella-cli/src/tests.rs`; `crates/panobella-tauri/src-tauri/src/commands/integrations.rs` |
| Managed defaults | `crates/panobella-project/src/managed_config.rs`; `crates/panobella-tauri/src-tauri/src/settings.rs` (`managed_defaults_cannot_pre_set_security_class_preferences`) |
| Received files | `crates/panobella-core/src/input_guard.rs`; `input.rs`; `raw/dng.rs`; `dng_opcodes.rs` |
| Export manifests | `crates/panobella-roundtrip/src/manifest_paths.rs`; `crates/panobella-cli/tests/external_editor_roundtrip_cli_tests.rs` |
| C ABI handles | `crates/panobella-cabi/src/lib.rs` |
| Bundle redaction | `crates/panobella-diagnostics/src/redact.rs`; `src/crash.rs` |
| Viewer asset scope | `crates/panobella-tauri/src-tauri/src/app_runtime.rs` (`viewer_asset_scope_grant_policy`) |

---

## 7. Open items

- **Grant elevation:** `grants_grant` is not itself grant-gated (§3.1).
- **Dialog provenance beyond reads:** `requires_user_path` is enforced at
  runtime only for content-read-back commands (§3.3).
- **Adapter hash pins:** adapters verify self-reported version strings, not
  binary SHA-256 hashes (§3.6).
- **Native CSP smoke check:** CSP is verified in Chromium; a one-time native
  WKWebView check remains open (§4.1).
- **Decoder limits:** limit expansion of compressed JPEG XL metadata boxes and
  file-length checks for non-DNG RAW inputs (§3.11).
- **CLI log redaction:** remaining ad-hoc redaction sites for CLI args are
  tracked in [ROADMAP.md](../../ROADMAP.md).
