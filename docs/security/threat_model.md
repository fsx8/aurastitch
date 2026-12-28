# AuraStitch desktop threat model

Status: living document, first revision 2026-10-14; findings F1/F2/F3/F6 closed
2026-10-15 (see the register for pointers). 2026-10-17 security round 2: **F4
investigated, narrowed, and closed as accepted-risk** (§4.1 + register), O4
closed (updater gate now pinned by tests), O5 closed (crash backtraces
path-redacted in bundles; `--redact-paths` project redaction extended to
seam-constraint refs + GPS; residual `project.json` exposure documented in the
pre-share checklist), and the bundle-redaction helpers were hoisted out of the
CLI into the shared `aurastitch-diagnostics::redact` module (see §5.1).
2026-12-26: project folders can no longer choose which adapter program runs, or
run hooks because the user enabled their own (F7, F8); received files, export
folders and C ABI handles are covered (§3.11, §3.12, F9 to F13). It says what the enforcement defends against and what it does not. Every mechanism below is anchored to the
code as of this revision; anchors are `file:line` and were verified against the
source at writing time. Line numbers will drift — re-verify against the named
symbol when an anchor looks stale.

This document describes the **desktop app** (Tauri shell in
`crates/aurastitch-tauri/`) plus the process surfaces it reaches (bundled CLI,
hook executables, external editors, adapter tools). The CLI/SDK/engine have no
renderer and no IPC policy layer; where their behavior differs (notably the
external-editor fingerprint check, §3.7) the difference is called out.

---

## 1. Assets and trust boundaries

### 1.1 Assets worth protecting

| Asset | Why | Primary defender |
|---|---|---|
| **User files — deletion integrity** | The app auto-prunes caches and scratch dirs during normal operation. A bug that "cleans up" a user-picked or project-owned path is unrecoverable data loss. | Typed path provenance (`AutoDeletableMarker`, §3.2) |
| **User files — content integrity** | Project saves, metadata repair, output writes, and layer exports overwrite files. | IPC risk classification (`FilesystemMutation` requires a grant, §3.1) + `requires_user_path` intake (§3.3) |
| **Project confidentiality** | Projects embed absolute source paths, shooting locations (via images), lenses, and editing technique. Support bundles and crash reports can carry these off the machine. | Local-first defaults, bundle redaction (§5.1) — weakest link is "user shares a bundle" |
| **Process integrity** | The app launches external processes (hooks, editors, adapter tools, `xdg-open`/`open`, the bundled CLI). Each launch is arbitrary code execution by design once triggered. | Hooks double-opt-in (§3.4), editor approval + fingerprint (§3.7), adapter pins (§3.6), URL scheme allowlist (§3.8) |
| **External-tool supply chain** | Adapters and hooks run third-party binaries whose on-disk identity can change between runs. | Adapter version pins (§3.6), editor SHA-256 fingerprints (§3.7); hooks are *not* pinned (residual risk, §4) |
| **Update supply chain** | The self-updater replaces the app binary. | Signature-pinned updater endpoint, opt-in checks (§3.9) |

### 1.2 Trust boundaries

```
┌────────────────────────────────────────────────────────────────┐
│ Webview renderer (React, local frontendDist)                    │
│  - untrusted-by-policy: every security-relevant action must go  │
│    through invoke() into the IPC policy layer                   │
└──────────────┬─────────────────────────────────────────────────┘
               │ Tauri IPC (invoke), classified + grant-checked
┌──────────────▼─────────────────────────────────────────────────┐
│ Rust core (src-tauri + workspace crates) — trusted              │
│  - owns: grant store, provenance typing, settings, jobs         │
└───┬───────────┬───────────────┬──────────────┬─────────────────┘
    │           │               │              │
    ▼           ▼               ▼              ▼
 hooks.json   external      adapters.json   asset protocol
 hooks (arbitrary executables; app ↔ external tools boundary)  ← arbitrary third-party code
```

- **Renderer ↔ Rust core (IPC).** The renderer is a webview: any XSS/renderer
  compromise becomes an IPC caller. The policy layer (§3.1) classifies every
  command; the grant store (§3.1.2) gates high-risk classes. This boundary is
  *policy*, not a security sandbox — see §4.1 for what a compromised renderer
  can still do.
- **App ↔ external editors/tools.** Anything launched (`hooks`, editor
  presets, adapter binaries) runs with the user's privileges and can do
  anything the user can. The app's defenses here are consent (opt-in/approval)
  and identity (pins/fingerprints), not containment. The hook runner at least
  strips the environment and confines its working directory (§3.4).
- **App ↔ project directories.** A project folder can carry
  `.aurastitch/hooks.json` and `.aurastitch/adapters.json`. These are
  *untrusted input*: opening or rendering a hostile project must neither
  choose a program to run nor weaken a check on one (§3.4, §3.6).
- **App ↔ received files.** Photographs, RAW files, ICC profiles, OCIO
  configurations and export folders with their manifests may come from anyone.
  Every size, offset and path in them is untrusted (§3.11, §5.3).
- **Library ↔ host program.** A program that embeds the C ABI is trusted like
  any native caller, but its likeliest mistakes, a stale handle or a double
  free, must be errors (§3.12).
- **Machine-level config.** `managed_defaults.json` under the global config
  dir (`/etc/aurastitch`, `%PROGRAMDATA%\AuraStitch`,
  `/Library/Application Support/AuraStitch`, or `$AURASTITCH_GLOBAL_CONFIG_DIR`)
  is trusted *administrative* input: whoever can write it sets default
  preferences for every user on the machine (§3.10).
- **Network.** The app is local-first: the only network egress by default is
  the self-updater, and it is disabled unless the user turns it on (§3.9).
  The webview serves local content under a configured CSP (Finding F3 —
  closed; see §4.1).
- **Support bundles.** A user-initiated archive that aggregates diagnostics,
  project state, logs, crash reports and hook records — the primary
  data-exfiltration channel (§5.1).

---

## 2. Threat model summary (who/what we defend against)

In scope:

- **T1 Renderer compromise** (XSS in the local frontend, malicious project
  content that reaches the renderer, a compromised frontend dependency):
  the attacker can call IPC. Defenses: command classification + grants +
  path intake validation. Honest scope: see §4.1 — this is *damage
  limitation*, not containment.
- **T2 Accidental data destruction** by our own code (cache pruning, scratch
  cleanup reaching user files). Defense: compile-time deletion policy (§3.2).
- **T3 Malicious/hand-edited project directory** trying to get code executed
  on open or render (project-scoped `hooks.json` and `adapters.json`), or to
  copy the user's other files into the project (export manifests).
- **T4 Supply-chain swap** of an approved external editor or adapter tool
  between approval and use.
- **T5 Silent network egress / forced update** — updater must not phone home
  or install without explicit opt-in.
- **T6 Unintended disclosure** when the user shares diagnostics.
- **T7 Malformed or hostile media files** that crash the app or exhaust its
  memory. Damage limitation: sizes are checked before memory is reserved, but
  decoding happens inside the app's own process (§3.11, §4.2).

Explicitly out of scope (§4): malware already running at user privilege,
kernel/native RCE in dependencies, social engineering the human into clicking
"grant", and physical access.

---

## 3. Per-primitive analysis

### 3.1 IPC command classification + call-site symmetry

**Files:** `crates/aurastitch-tauri/src-tauri/src/ipc.rs`,
`crates/aurastitch-tauri/src-tauri/src/app_runtime.rs` (registry),
command bodies under `crates/aurastitch-tauri/src-tauri/src/commands/`.

**Mechanism.** Every command registered in the single `generate_handler!`
(`app_runtime.rs:579`) must appear in exactly one of two static tables:

- `POLICIES` (`ipc.rs:85`) — security-relevant; each entry carries a
  `CommandCapability` (`ipc.rs:59`), a `CommandRisk`
  (`ipc.rs:33`), and `requires_user_path`. The command body must start with
  `ipc::authorize(_in_window)(name, capability)` (`ipc.rs:1148/:1154`), which
  enforces call-site/policy symmetry twice: the runtime check rejects a
  command whose *runtime capability tag* does not match the policy entry
  (`ipc.rs:1159-1164`), and then consults the grant store for high-risk
  classes (`ipc.rs:1166-1173`).
- `SAFE_NO_POLICY_COMMANDS` (`ipc.rs:773`) — reads or in-memory-only
  mutations recoverable via undo/autosave.

`CommandRisk::requires_explicit_grant` (`ipc.rs:47`) selects the three
classes that consult the grant store: `ProcessLaunch`,
`ExternalAutomation`, `FilesystemMutation`. `ReadOnly` and
`ProjectMutation` never do — a deliberate usability trade (documented in
`ipc.rs:42-46` and asserted in the matrix test at `ipc.rs:1880`).

**Threat addressed.** T1 (partial): an unclassified filesystem-mutating or
process-launching command cannot silently appear; the tables and the
`authorize` calls are locked together by architecture tests (§6), so drift in
either direction (policy without enforcement, or an `authorize` call against a
nonexistent policy) fails CI.

**Limitations.**
- The policy table is *metadata*: the `authorize` call is a manual first
  statement in each command body, not a wrapper. The scanner tests detect a
  *missing* call, but cannot detect an `authorize` call that is not first, or
  a body that performs the sensitive action before authorizing.
- `requires_user_path` is enforced only for the commands that return file
  contents (Finding F2). For the others nothing at runtime verifies that a path
  argument came from a native dialog; the `user_picked_*` intake helpers (§3.3)
  validate shape, not provenance.
- The `cache_check` policy has no runtime `authorize` call by design
  (carve-out list at `ipc.rs:1599`).

### 3.1.2 Per-window capability grants, persistence, AppAdmin gating

**Files:** `ipc.rs:894-1115` (baseline, `GrantStore`, `WindowGrants`),
`crates/aurastitch-tauri/src-tauri/src/commands/grants.rs`,
`crates/aurastitch-tauri/src-tauri/src/settings.rs:405`,
`app_runtime.rs:476-480`.

**Mechanism.**
- `BASELINE_GRANTED_CAPABILITIES` (`ipc.rs:914`) pre-grants the main window
  every capability whose policies include a grant-gated risk, so current
  behavior is preserved (asserted by `baseline_grants_cover_high_risk_capabilities`,
  `ipc.rs:1654`). `FileDialog`/`AppRead` are excluded — their risks never
  consult the store.
- `WindowGrants` (`ipc.rs:1000`) keeps one `GrantStore` per window label.
  Unknown windows are **fail-closed** (`ipc.rs:1026-1035`); only `main` is
  auto-populated (`ensure_main_baseline`, `ipc.rs:1018`).
- `grants_grant`/`grants_revoke` (`grants.rs:44/:66`) are the only mutators
  via IPC, tagged `AppAdmin` (`ipc.rs:143-153`). They persist the resulting
  non-main-window snapshot to `settings.json`
  (`persist_grants_snapshot`, `grants.rs:88`; `PersistedGrantsV1`,
  `settings.rs:351`, which deliberately excludes `main` at
  `settings.rs:379-396`).
- At startup the persisted snapshot is applied (`app_runtime.rs:478-480`);
  `apply_snapshot` (`ipc.rs:1095`) skips the main window so persistence can
  never weaken or alter the baseline (`apply_snapshot_cannot_alter_main_baseline`,
  `ipc.rs:1972`).

**Threat addressed.** T1 (partial) and *blast-radius control*: a secondary
window (e.g. a spawned viewer) starts with zero grants, so a compromise of
that window cannot invoke `ProcessLaunch`/`FilesystemMutation` commands until
someone grants them (`spawned_window_does_not_inherit_baseline_grants`,
`ipc.rs:2017`; matrix test `ipc.rs:1880`). This also gives the audit story:
grant state is introspectable (`grants_list`, `ipc_command_policy` —
`grants.rs:13/:30`) and survives restarts.

**Limitations (honest).**
- **Grant elevation is itself reachable without a grant.** `grants_grant` is
  classified `ProjectMutation` risk (`ipc.rs:143-150`), which never consults
  the grant store; the `AppAdmin` check in `authorize_in_window` only compares
  capability *tags*. Any window that can invoke IPC can therefore grant any
  capability to any window, including itself. The per-window model today
  defends against *bugs and accidents*, not against a compromised renderer —
  this is acknowledged in the module docs (`ipc.rs:23-25`: "cross-window or
  cross-origin isolation beyond this per-window split is a future revision")
  and in `grants.rs:42-43` (the elevation dialog is future work).
- **The baseline means main is all-powerful.** Compromise of the main window
  sits at every capability by default; revocation UI for end users does not
  exist yet.
- Grants are process-global; there is no per-origin distinction because the
  app loads a single local frontend.

### 3.2 Typed path provenance — deletion integrity

**Files:** `crates/aurastitch-paths/src/lib.rs`,
`crates/aurastitch-tauri/src-tauri/src/paths.rs` (IPC intake),
`crates/aurastitch-tauri/src-tauri/src/services/fs.rs` (canonicalization).

**Mechanism.** `ProvenancePath<P>` (`lib.rs:78`) tags every path with one of
`UserPicked` / `ProjectOwned` / `AppCache` / `AppScratch`
(`lib.rs:44-50`). The `AutoDeletableMarker` trait (`lib.rs:141`) is
implemented **only** for `AppCache` and `AppScratch` (`lib.rs:143-144`), and
the deletion helpers `safe_remove_dir_all` / `safe_remove_file` /
`safe_remove_dir_all_if_exists` (`lib.rs:150/:159/:165`) require
`P: AutoDeletableMarker`. Passing a `ProvenancePath<UserPicked>` or
`ProvenancePath<ProjectOwned>` is a **compile error** — the
"auto-prune must never reach user data" policy is enforced by rustc, not by
review. The impl matrix is positively asserted by
`auto_deletable_marker_impl_matrix` (`lib.rs:213`), so an accidental
`impl AutoDeletableMarker for UserPicked` fails a test.

Renderer-supplied path strings enter only through `user_picked_*`
constructors (`paths.rs:80/:91/:102`), which reject URL-like input
(`reject_url_like_path`, `lib.rs:124`), require existence (or an existing
parent for save targets), and canonicalize. `services/fs.rs:13-24` wraps
these as the standard intake for filesystem commands.

**Threat addressed.** T2 (primary): cache pruning, scratch cleanup, and
checkpoint deletion are structurally unable to delete user-picked or
project-owned paths. Secondarily, URL-confusion intake bugs (`file://…`
strings, empty paths) are rejected at the boundary.

**Limitations.**
- The type system cannot stop *untyped* `std::fs::remove_*` calls. The
  guarantee holds only where code paths actually use the typed helpers;
  nothing greps for stray `remove_dir_all` at CI time (the positive-impl test
  covers marker regressions, not call sites).
- `into_path_buf()` (`lib.rs:99`) intentionally untypes; the protection ends
  where the type is erased, and a few call sites legitimately need the bare
  path (e.g. saving a user-picked output).
- `UserPicked` intake validates *shape*, not *consent*: any existing absolute
  path passes (see §4.1).

### 3.3 Renderer path intake (`user_picked_*`) and dialog commands

**Files:** `crates/aurastitch-tauri/src-tauri/src/paths.rs`,
`crates/aurastitch-tauri/src-tauri/src/dialog_picks.rs` (per-window dialog
provenance registry),
`crates/aurastitch-tauri/src-tauri/src/commands/dialogs_system.rs`.

**Mechanism.** Native pickers (`dialog_open_files`/`dialog_open_folder`/
`dialog_save_file`, `dialogs_system.rs:157/:189/:220`) are the intended source
of paths; the returned strings flow back through `user_picked_*` on the next
command. Since the F2 closure (2026-10-15), every dialog-returned path is
stamped into a per-window session registry (`dialog_picks.rs`), and the
content-read-back class enforces it: `read_text_file` and
`batch_builder_manifest_read` refuse paths that were not picked in a dialog
(`read_text_file_checked`, `dialogs_system.rs:66`). `read_text_file` still
caps reads at 8 MiB and refuses non-regular files (`dialogs_system.rs:49-81`);
`open_external` accepts only `http`/`https`/`mailto` with a host
(`validate_external_url`, `dialogs_system.rs:103`; tests at `:320-347`).

**Threat addressed.** URL-scheme confusion (`file:`, `javascript:`) and
directory writes via save paths with nonexistent parents; oversized reads;
and (F2) arbitrary-file reads by a compromised renderer — the read-back
primitive is now scoped to dialog-picked files per window.

**Limitations.** The dialog-stamped read class covers `read_text_file` and
`batch_builder_manifest_read`; other read-shaped commands intentionally keep
their existing controls (typed projections, launch/mutation commands — the
per-command survey is recorded in register F2). `open_path`
(`dialogs_system.rs:12`) still opens any existing path with the OS handler,
and `requires_user_path` beyond the enforced read-back class remains advisory
intent. See Finding F2 for the closure scope.

### 3.4 Hooks — arbitrary command execution behind a double opt-in

**Files:** `crates/aurastitch-project/src/hooks.rs` (schema),
`crates/aurastitch-engine/src/hooks.rs` (runner),
`crates/aurastitch-tauri/src-tauri/src/services/hooks.rs` (desktop gate),
`settings.rs:191-220` (preferences), `commands/jobs.rs:1181-1216` (wiring),
`commands/integrations.rs:198-360` (status/validate/preview/test surface).

**Mechanism.** Two independent switches must both be on:
1. **Config file** `hooks.json` (user scope: config dir, overridable via
   `AURASTITCH_HOOKS_CONFIG` — `project/hooks.rs:8-13`; project scope:
   `<project>/.aurastitch/hooks.json` — `:15-18`) must set `enabled: true`
   (defaults to `false`, `project/hooks.rs:74-75`).
2. **Runtime enable** in desktop preferences: `hooks.enabled &&
   hooks.acknowledged_risks` (`services/hooks.rs:17-19`; both default
   `false`, `settings.rs:213-219`). `load_hooks_for_job` returns nothing
   unless `EngineHookSettings.enabled` (`engine/hooks.rs:245-247`;
   `engine/lib.rs:102-129`).

A project's own `hooks.json` needs a third one, `hooks.allow_project_config`,
which is off by default and which managed defaults cannot turn on: a user who
enabled hooks for their own scripts has not agreed to those of every project
opened later. The create job says so in its log when it leaves out a project's
`hooks.json`.

Because these are required, *opening a hostile project* that ships
`.aurastitch/hooks.json` executes nothing by itself (test:
`hooks_are_disabled_by_default_even_if_config_is_enabled`,
`crates/aurastitch-engine/tests/hooks_integration.rs:369`). The desktop
create job additionally warns instead of running when the preference toggle is
on but risks were never acknowledged (`jobs.rs:1213-1216`), and the
`job_start_hooks_test` job refuses outright (`integrations.rs:352-354`).

Hardening inside the runner (defense against *hook bugs* more than hook
malice): the child environment is cleared to a `PATH`/`TMPDIR` allowlist plus
explicit `AURASTITCH_*` context variables (`apply_minimal_env`,
`engine/hooks.rs:145-159`, applied at `:374-388`; env-leak test at `:580-639`);
`work_dir` selectors cannot escape the project directory
(`resolve_hook_work_dir`, `engine/hooks.rs:107-127`, escape test `:669-678`);
hooks run in their own process group with SIGKILL-on-timeout of the whole tree
(`:392-393`, `:552-563`); every run appends a structured event to
`hooks/hook_events.jsonl` with executable, args, work dir, outcome and exit
code (`:458-483`), and a `--version` probe is recorded per hook
(`query_hook_version`, `:161-211`) so bundles show *what ran*.

The IPC surface for hooks (`hooks_validate_config`, `hooks_preview_test`,
`job_start_hooks_test`) sits under the `Hooks` capability
(`ipc.rs:197-215`), and `hooks_preview_test`/`job_start_hooks_test` are
`ExternalAutomation` risk — grant-gated.

**Threat addressed.** T3 primarily: a malicious project directory cannot get
code executed without the user having previously enabled hooks, and project
hooks separately, in *preferences* *and* the config file being marked enabled. The structured
diagnostics make "what executed" auditable after the fact (support bundles
include the events, §5.1).

**Limitations.**
- Hooks are arbitrary commands **by design**; once both switches are on there
  is no per-hook approval, no hash pinning of hook executables, and no
  signature. A malicious *user-scope* config (`hooks.json` in the user config
  dir) is fully trusted the moment the user opted in.
- The switches are stored in `settings.json`, which anything running as the
  user can write. Managed defaults cannot pre-set them (Finding F6).
- The IPC `Hooks` capability protects the *desktop* toggles; the CLI/engine
  have their own flag plumbing with no acknowledgment concept — a scripted
  `aurastitch-engine` run enables hooks purely by flags. That is consistent
  with CLI automation trust (same user), but the "double opt-in" property is
  a desktop-app property, not a product-wide one.
- On the command line, `--hooks` covers the user's and the project's file at
  once. It is a choice for that run, so the project's file should be read first
  when the project came from someone else (`docs/automation_hooks.md`).

### 3.5 Desktop Create in-memory envelope guard

**Files:** `crates/aurastitch-tauri/src-tauri/src/commands/jobs.rs:1231-1277`.

**Mechanism.** Wide-depth formats (EXR f32, 16-bit PNG/JXL/TIFF) render
fully in memory (no out-of-core spill). Before rendering, the job computes
`width × height × bytes_per_px` and rejects anything above
`IN_MEMORY_OUTPUT_CAP_BYTES` (8 GiB, `jobs.rs:1239`) with an actionable
error pointing at the 8-bit out-of-core path (`:1253-1276`). Storage
feasibility of the out-of-core path is checked separately by pipeline
preflight (`jobs.rs:1158-1179`).

**Threat addressed.** Not adversarial: a renderer-triggered request for an
absurd canvas would otherwise OOM-kill the whole app mid-render, taking the
session (unsaved project state) with it. The guard converts a crash into a
clean, recoverable error — a denial-of-service-against-yourself guard that
protects process integrity of the *session*.

**Limitations.** The cap is a constant; it does not adapt to actual available
RAM. A machine with less than the buffered size can still be pushed into
swap by a render under the cap.

### 3.6 Adapter pins (`adapters.json`)

**Files:** `crates/aurastitch-project/src/adapters.rs` (schema and
`load_effective_adapters`, the only place where the two files are combined),
`crates/aurastitch-plugins/src/lib.rs` (`query_tool_version`,
`verify_tool_pin`), `crates/aurastitch-pipeline/src/lib.rs`
(`load_adapters_config`), `commands/integrations.rs` (desktop status, inventory
and the editor of the user's file).

**Mechanism.** The user's `adapters.json` sets a tool up as
`ToolPinV1 { executable, pinned_version, version_args }`. The project's
`<project>/.aurastitch/adapters.json` can only tighten that:

- it may require a version of a tool the user has set up, on top of the user's
  own pin;
- it may set `allow_nondeterministic: false`;
- everything else in it, an executable, version arguments, a tool the user has
  not set up or `allow_nondeterministic: true`, is ignored and reported: in the
  Plugins & adapters panel on the desktop, as a warning in the log otherwise. A
  render that needs a tool which only the project names fails and says so.

An invalid file is an **error**, never silently ignored. Before an adapter
starts its tool, it asks the tool for its version (with a time limit and a
reduced environment) and refuses to run unless that matches the user's pin and
the project's requirement, compared as version numbers: a pin of `4.2` accepts
`4.2.1`, not `14.2` or `4.20`. Without a user pin the adapter refuses too.
Only the user's `allow_nondeterministic: true` lifts that. The inventory uses
the same query and the same comparison as a run, and needs the `ExternalTools`
capability because it starts the configured programs.

**Threat addressed.** T3: no field of a project reaches a process launch or
relaxes a check. T4 (partial): an unknown tool version cannot enter the render
path silently.

**Limitations.** The version is what the program itself reports, not a hash: a
replaced binary that reports the same version passes. This is a determinism
gate first; as a security gate it is weaker than the editor fingerprint (§3.7).
The desktop panel edits the user's file, so a compromised renderer that holds
the `ExternalTools` grant could name a program there (§4.1).

### 3.7 External editors — approval + SHA-256 fingerprint

**Files:** `crates/aurastitch-project/src/external_tools.rs:17-36` (schema;
the shared invariant `validate_editor_launch_approval` at `:284`),
`commands/integrations.rs:930-1090` (desktop approval/launch),
`crates/aurastitch-cli/src/main.rs:7896` (CLI enforcement),
`crates/aurastitch-cli/src/main.rs:14167` (handoff launch path).

**Mechanism.** An `ExternalEditorV1` carries `approved`, `approved_at`,
`last_verified_version`, and `executable_sha256` (`external_tools.rs:28-35`).
Saving a config from the desktop refreshes the metadata: unapproved editors
get their hash cleared; approved ones get the current file's SHA-256 and a
probed version recorded (`refresh_external_editor_approval_metadata`,
`integrations.rs:930-950`).

The **CLI** (used by the handoff/automation path) enforces the full
invariant before every launch (`validate_external_editor_approval`,
`cli/src/main.rs:7896`): approved, absolute existing executable, a
stored fingerprint *must exist* ("revoke and re-approve so a SHA-256 is
captured"), and the current file's SHA-256 must match. The desktop handoff
job (`job_start_external_tools_handoff`, `integrations.rs:1117`) shells out
to the bundled CLI (`resolve_cli_binary`, `:1018-1063`), so its editor
launches go through this check (`cli/src/main.rs:14167`).

Since the F1 closure (2026-10-15) the desktop "open path with editor" flow
enforces the same invariant: `validate_external_editor_launch`
(`integrations.rs:954`) delegates to the shared
`aurastitch_project::external_tools::validate_editor_launch_approval`
(`external_tools.rs:284`), so CLI, handoff, and direct desktop launch all
refuse a swapped binary with the same error.

**Threat addressed.** T4: a swapped/replaced editor binary after approval is
detected at launch and blocks with "fingerprint changed; revoke and
re-approve" instead of executing the imposter (locked by
`external_editor_approval_rejects_unapproved_and_changed_fingerprint`,
`cli/src/main.rs:16401`, plus the desktop/project-side tests
`validate_external_editor_launch_refuses_swapped_binary`
(`integrations.rs:1363`) and
`editor_launch_approval_rejects_unapproved_missing_and_changed_fingerprint`
(`external_tools.rs:388`)).

**Limitations / FINDING F1 (medium) — CLOSED 2026-10-15.** Historical record:
the direct desktop launch path (`external_tools_open_path` →
`launch_path_with_editor` → `validate_external_editor_launch`) used to check
only `approved` + absolute-existing-file, without comparing the stored
`executable_sha256` at launch time — diverging from the CLI invariant.
**Closed:** the shared
`aurastitch_project::external_tools::validate_editor_launch_approval`
invariant now backs every launch path (CLI, handoff, and direct desktop —
see the mechanism above); the "cheap fix" this paragraph suggested is
exactly what shipped.

### 3.8 OS-open commands (`open_path`, `open_containing_folder`, `open_external`)

**Files:** `crates/aurastitch-tauri/src-tauri/src/commands/dialogs_system.rs:12-46`,
`:228-263`, `:266-280`.

**Mechanism.** `open_external` allows only `http`/`https`/`mailto` with a
non-empty host and rejects control characters
(`validate_external_url`, `:84-114`) — `file:`, `javascript:`, and custom
schemes are refused (tests `:286-293`). `open_path`/`open_containing_folder`
resolve through `canonical_existing_local_path` (URL-like rejection +
canonicalization, `services/fs.rs:18`). All three are `OpenExternal`
capability / `ProcessLaunch` risk → grant-gated (baseline-granted for
`main`).

**Threat addressed.** Renderer-triggered launch of arbitrary schemes
(handler-confusion, `file:` opens) and non-path junk passed to `open`/
`xdg-open`/`explorer`.

**Limitations.** `open_path` accepts any existing path (not just
dialog-picked ones); with the baseline grant a compromised main renderer can
open any file/folder with the OS default handler. `open_external` can still
open any https URL (expected — that is its job).

### 3.9 Self-updater

**Files:** `crates/aurastitch-tauri/src-tauri/src/updater.rs`,
`crates/aurastitch-tauri/src-tauri/tauri.conf.json` (`plugins.updater`),
`settings.rs:333-338` (`UpdatesRuntimeSettingsV1`).

**Mechanism.** The updater is the application's **only** Tauri plugin,
registered in exactly one place (`updater.rs:86-89`; invariant noted in
`app_runtime.rs:519-521`). Checks/download/install happen in Rust; the JS
side stays plugin-free. `updates_check_now` (`updater.rs:34-84`) refuses
unless `preferences.updates.auto_check` is on (default `false`,
`settings.rs:333-338`); the endpoint is pinned in `tauri.conf.json` with a
minisign public key, so installs are signature-verified by the Tauri
updater. The command itself is IPC-classified (`ExportCreate`,
`ipc.rs:588-593`).

**Threat addressed.** T5: no phoning home by default, no silent update
channel, signed artifacts only. The renderer cannot bypass the preference
gate (it is checked server-side of IPC, `updater.rs:24-35`).

**Limitations.** The capability is `ExportCreate` with `ProjectMutation`
risk — not grant-gated. Enforcement rests on the settings flag. An attacker
who can write `settings.json` can enable checks, but such an attacker is
already inside the trusted boundary.

### 3.10 Global config search path (`AURASTITCH_GLOBAL_CONFIG_DIR`)

**Files:** `crates/aurastitch-project/src/managed_config.rs`,
`crates/aurastitch-tauri/src-tauri/src/settings.rs:65-76`, `:469-517`.

**Mechanism.** `managed_defaults.json` is searched in exactly one place:
`$AURASTITCH_GLOBAL_CONFIG_DIR` or the per-OS global dir
(`managed_config.rs:78-108`; Windows `%PROGRAMDATA%\AuraStitch`, macOS
`/Library/Application Support/AuraStitch`, Linux `/etc/aurastitch`).
Loading is **best-effort and non-executable**: missing is fine, invalid is a
warning + ignore (`managed_config.rs:118-170`), and the JSON is deep-merged
as the *base* preference layer under user overrides
(`settings.rs:491-496`; user-wins test at `settings.rs:814`).

**Threat addressed.** Fleet-managed defaults (the feature's purpose). As a
trust boundary it must be read the other way: **whoever can write the global
config dir owns preference defaults for every local user.**

**Limitations / Finding F6 (closed).** Managed defaults cannot set the
*security-relevant* preferences: `hooks.enabled`, `hooks.acknowledged_risks`,
`hooks.allow_project_config` and `updates.auto_check` are removed from the
managed JSON before the merge, so only the user can turn them on. Every other
preference can still be given a default by whoever can write the directory.

Related config-scope notes: individual config files have their own env
overrides (`AURASTITCH_HOOKS_CONFIG` `project/hooks.rs:9`,
`AURASTITCH_ADAPTERS_CONFIG` `adapters.rs:12`,
`AURASTITCH_EXTERNAL_TOOLS_CONFIG` `external_tools.rs:9`, and the desktop
`AURASTITCH_CONFIG_DIR`/`AURASTITCH_CACHE_DIR`
`src-tauri/src/paths.rs:44-72`). All are environment-scoped — they inherit
the trust of the process environment, which is user-owned on desktop.

### 3.11 Received files: sizes, offsets and file kinds

**Files:** `crates/aurastitch-core/src/input_guard.rs` and its callers in
`input.rs`, `raw/dng.rs`, `dng_opcodes.rs`, `export/metadata.rs`,
`export/formats/jp2.rs`, `color/`, and `hashing.rs`, `io.rs` and `template.rs` in
`crates/aurastitch-project/src/`.

**Mechanism.**
- Whole-file reads accept ordinary files only, so a link to a pipe or a device
  can neither hang the app nor fill the memory. The same goes for every image,
  mask, patch layer and seam-constraint layer a project, manifest or bundle
  names (`open_regular_file`, `open_image`); links to ordinary files work, and
  so do files of any length. A path typed on the command line for a document
  may still be a pipe. Project files, templates, hook and adapter
  configurations, ICC profiles and OCIO configurations are read up to 1 GiB.
- The size a JPEG 2000 or JPEG XL header announces is compared with the length
  of the file before decoding. Images up to 2^28 samples (89 megapixels of RGB)
  always pass; larger ones need a byte per 8192 samples, far less than any
  photograph takes, up to 2^33 samples. The JPEG XL decoder also gets a memory
  limit that fits the announced size, because its frames can be larger than the
  image.
- DNG sensor data is checked against the file before the buffer is allocated:
  the exact length for uncompressed data, one bit per sample for lossless JPEG.
- The other raster formats keep the 512 MiB limit of the `image` crate.
- Offsets and lengths from a file are added with overflow checks
  (`input_guard::slice_at`).

**Limitations.** RAW formats other than DNG are sized by the `rawloader` crate,
which checks dimensions but not against the file. Compressed metadata boxes in a
JPEG XL file are expanded by the decoder without a limit of ours. Decoding runs
in the app's process, without a sandbox.

### 3.12 C ABI handles

**Files:** `crates/aurastitch-cabi/src/lib.rs`.

**Mechanism.** The slot behind an `as_project_t` handle is never freed.
`as_project_free` takes the project out of it under a lock, and every other call
clones a reference under the same lock. Using a freed handle, or freeing it
twice, even from several threads at once, is therefore an error instead of
undefined behavior. The cost is a few dozen bytes per opened project until the
process ends.

**Limitations.** A pointer that never came from the library, and a string freed
twice with `as_string_free`, remain undefined behavior, as the header says.

---

## 4. Explicit non-goals and residual risks

### 4.1 Renderer compromise beyond the policy layer

The IPC layer is **policy, not a sandbox**. A fully compromised main-window
renderer can, today:

- Re-grant any capability to any window via `grants_grant` (see §3.1.2 — the
  elevation path is not itself grant-gated).
- Read files via `read_text_file` (`dialogs_system.rs:49-81`,
  `AppRead` is never grant-gated) — **FINDING F2 (medium) — CLOSED
  2026-10-15**: the historical "read any existing local file up to 8 MiB"
  exfiltration primitive is gone; `read_text_file` (and
  `batch_builder_manifest_read`) now refuse paths that were not picked in a
  native dialog this session (per-window `dialog_picks.rs` registry — see
  §3.3). The remaining exposure for this bullet is the set of files the user
  actually picks into the app during the window's lifetime.
- Read files through the **asset protocol**, a renderer-reachable read channel
  that sits *outside* the IPC policy layer entirely. **Finding F4 (low) —
  CLOSED 2026-10-17, narrowed + accepted** (see §4.3 for the full analysis):
  the static scope shrank from nine path variables to the minimal
  behavior-preserving set (`$HOME/**` + `$TEMP/**`, `tauri.conf.json`), and
  the runtime per-viewer widening shrank from "target's parent, always
  recursive" to a target-shape-derived grant set
  (`viewer_asset_scope_grants`, `app_runtime.rs`: directory targets grant the
  directory itself; JSON manifests grant the file + parent; raster panoramas
  grant the file only). What remains is the accepted product cost of
  "open any pano anywhere": a compromised renderer can still read any file
  under `$HOME` without touching IPC.
- Write within everything it can convince the core to write: any command
  classified `ProjectMutation` (in-memory project state, which autosave/
  recovery will then flush to the project path) and any `FilesystemMutation`
  command while the baseline grant is in place — including `project_save`,
  `metadata_fix_apply`, `batch_builder_manifest_write` — with paths of its
  choosing subject to the `user_picked_*` shape checks.
- Invoke any `SAFE_NO_POLICY_COMMANDS` entry unconditionally. This is by
  construction (the safe list is the security argument), so the list must be
  kept honest: anything that writes files or spawns processes must move out
  of it (the tests force an explicit decision per command, §6).

What keeps this list from being catastrophic: the renderer loads only local,
statically-built frontend code, there is no remote content pipeline into the
webview, and no CSP is needed for that threat if injection never happens —
and as of the F3 closure (2026-10-15) there **is a CSP configured**:
`tauri.conf.json` `app.security.csp` (+ a matching `devCsp` for Vite HMR)
per Tauri v2 guidance, verified to mount the production dist bundle with
zero `securitypolicyviolation` events in Chromium. A future injection bug
now degrades from "arbitrary renderer compromise" toward "broken app" in the
browser-verified surface (the native WKWebView shell smoke check remains a
recommended one-time follow-up — see register F3).

### 4.2 Other out-of-scope threats

- **Local malware at the same user privilege.** Anything running as the user
  can replace the app bundle, the settings, hooks.json, the editor binaries,
  and the cache. We do not defend against peer processes; OS-level
  protections (notarization, Gatekeeper, file permissions) are the layer for
  that.
- **Native memory corruption** in the Rust core or its dependencies. Out of
  scope for this document. Twelve crates forbid `unsafe`. Outside tests,
  our own `unsafe` code is in:
  - the C ABI (`aurastitch-cabi`, §3.12);
  - calls into C and system libraries: the JPEG 2000 encoder
    (`export/formats/jp2.rs`), HEIF decoding on macOS (`input_heif_macos.rs`),
    the free-space query (`pipeline/preflight.rs`), and on the desktop
    `macos_terminate.rs`, `sleep_inhibit.rs` and `services/session_runtime.rs`;
  - signals and process groups: `engine/hooks.rs`, `engine/daemon.rs`,
    `engine/sleep_inhibit.rs` and `plugins/lib.rs`;
  - memory-mapped scratch files (`render/tiled_output.rs`,
    `export/deepzoom.rs`): both map files the app writes itself, never a file
    the user picked;
  - plain-data casts for shader parameters in `aurastitch-gpu`.

  Decoders written in C (OpenJPEG) see hostile input directly.
- **Crate/npm supply chain.** `cargo deny` checks advisories, licences and sources, and the toolchain is pinned, but the dependencies themselves are trusted, not reviewed.
- **Social engineering the human.** Every consent gate here (hooks
  acknowledgment, editor approval, capability grants) is a dialog away from
  being granted by a confused user. We make grants *visible and revocable*
  (roadmap), not foolproof.
- **The bundled CLI as a bypass.** The desktop app shells out to
  `aurastitch-cli` for handoffs (`integrations.rs:1146`). The CLI has its own
  flag surface with no IPC policy layer; a renderer compromise could not
  reach it directly (the desktop wrapper fixes the arguments), but any local
  process can invoke the CLI with arbitrary flags. That is equivalent to any
  other local tool and out of scope.

### 4.3 F4 post-mortem — why the asset-protocol scope is what it is (2026-10-17)

Investigation verdict, recorded so nobody "simplifies" this back the wrong
way. The asset protocol is used by exactly one frontend consumer: the
standalone viewer (`viewer/support.ts` via `appConvertFileSrc`). Everything
else the app displays (frontend bundle, help assets, previews) goes through
the embedded frontendDist or IPC, never through `asset:` URLs.

Three consumption paths exist, and they need different grants:

1. **Launch/open targets** (double-click, `--viewer`, "open in new window").
   Every external open spawns its own process
   (`spawn_additional_instance_for_target`), whose setup hook grants the
   target. This is the widening at `app_runtime.rs` — now shape-derived
   (`viewer_asset_scope_grants`, unit-pinned by
   `viewer_asset_scope_grant_policy`): bundle directory targets grant the
   directory itself recursively (previously the *parent* was granted,
   exposing the bundle's siblings), JSON manifests grant the file plus its
   parent recursively (manifests reference sibling assets and tile trees),
   and raster panoramas grant the file only.
2. **In-window drag-and-drop and recent-file opens inside a running viewer.**
   These targets are *not* the launch target, so no widening ever covers
   them — the **static scope is what makes them work**. This is why the
   static scope cannot shrink to "app resources + config": it is load-bearing
   for a product flow. A deny-by-default scope would require a new
   renderer-reachable "grant this path" IPC command, which moves the same
   exposure into the IPC layer while *widening* it (arbitrary paths instead
   of standard dirs) — strictly worse for T1 unless paired with
   dialog-provenance stamping (F2-style), which drag-and-drop paths do not
   have. Future direction if this is ever revisited: stamp drag-drop paths
   per window (the drag-drop event already carries them) and gate a
   `viewer_grant_asset_path` command on that registry.
3. **Hand-authored manifests with absolute asset paths outside the target
   directory.** Never covered by the widening in any revision; covered by the
   static scope only when under `$HOME`/`$TEMP`.

Accepted residual risk (documented, deliberate): a compromised renderer can
read any file under `$HOME` (plus `$TEMP`) without passing IPC, via
`fetch(convertFileSrc(...))`. Mitigating context: the renderer also holds the
F2-bounded `read_text_file` primitive and the baseline grants; the asset
channel's marginal exposure is "no 8 MiB cap, no IPC audit trail". The
narrowing kept every product flow working; the leftover risk is inherent to
shipping an in-window file viewer without a provenance-stamped grant system.

---

## 5. Data flows worth calling out

### 5.1 Support bundles — the exfiltration channel

`write_support_bundle_zip` / `write_minimal_support_bundle`
(`crates/aurastitch-cli/src/main.rs` — `write_support_bundle_zip` :4026,
`write_minimal_support_bundle` :7367) include, in the failure
path:

- `error.txt`, the **full `project.json`** (`:7376-7377` — absolute source
  image paths, cameras, lens groups, editing choices: this is the
  confidentiality-sensitive payload; the failure-path minimal bundle carries
  it **verbatim by design** for reproducibility, and the explicit
  `support-bundle --redact-paths` builder basenames asset refs, patch layers,
  lens profile sources and the files named in metadata notes, and drops GPS),
- the authored seam-constraint sidecar (see below, 2026-10-17),
- roundtrip audit reports (`collect_roundtrip_bundle_entries` →
  `roundtrip/reports/*`), render state/report/drift JSON,
- hook configs (`hooks/config.{user,project}.json`, `:7381`, via
  `collect_hook_config_bundle_entries`, `:4077`) and hook execution
  records (`hooks/` directory, `:7396-7424`),
- cache stats and captured CLI logs (`:7427-7441`),
- crash reports when included (`bundle_entries`,
  `crates/aurastitch-diagnostics/src/crash.rs:165`) — crash reports
  contain full captured backtraces (`crash.rs:83`), which routinely include
  absolute paths,
- the authored seam-constraint sidecar (`seam_constraints/<file>.png`,
  2026-10-17): the canonical content-addressed PNG that
  `project.seam_constraints` references rides like crash records do
  (canonical only, capped at that one file, best-effort).

Redaction state as of 2026-10-17 (the redaction helpers were hoisted out of
the CLI into the shared `crates/aurastitch-diagnostics/src/redact.rs`
module — one implementation behind CLI bundles and any future desktop
bundle path):

- **Hook records** — keyword/basename based:
  `redact_hook_bundle_bytes` (`diagnostics/src/redact.rs:141`) wraps
  `redact_hook_json_value` (:99): strips path-bearing keys to basenames and
  replaces values containing `secret`/`token`/`password`/`api_key`
  (`redact_hook_string`/`basename_if_pathlike`, `:84`/`:24`).
- **Crash reports** — path-redacted **unconditionally** in both bundle
  builders (`redact_crash_bundle_bytes`, `redact.rs:65`):
  `backtrace`/`location`/`message`
  are redacted token-wise per line, so frame lines keep function names and
  `file.rs:line:col` code locations while the machine-specific tree
  (including the username) collapses to basenames. No secret-keyword pass on
  crash text (hook-secret keywords legitimately appear in symbol names).
  Unconditional because basename redaction loses nothing support-useful for
  backtraces. Windows-style paths whose separators unix `Path` parsing
  ignores are handled by a backslash fallback (`basename_if_pathlike`).
- **`project.json`** — the explicit `support-bundle --redact-paths` pass
  basenames image/mask/seam-constraint asset references **and drops
  `metadata.gps`** (`redacted_project_bytes`, `redact.rs:184`; GPS is
  genuine location PII,
  so a shared bundle must not carry it silently). The **failure-path minimal
  bundle keeps `project.json` verbatim on purpose**: it exists to reproduce
  a stitch failure, which needs exact paths, cameras, and settings — the
  pre-share checklist below is the compensating control. Captured CLI logs
  and render/report JSONs also pass through as-is.

**Before sharing a bundle, check:** (1) `project.json` for paths, filenames,
and any GPS/orientation metadata you don't want to disclose — strip them (or
rebuild with `support-bundle --redact-paths`, which basenames asset refs and
drops GPS) if the bug doesn't need them; the failure-path bundle
intentionally carries the verbatim project; (2) `logs/` and
`render_state.json`/`report.json`/`drift_report.json` for paths; (3) crash
reports are path-redacted automatically (code locations kept), but their
panic *messages* can embed content snippets — skim them; (4) that hook
records are the redacted copies (they are, by construction, in the bundle
path). Crash reports are local-only by design (`crash.rs:1-6`) and
leave the machine only via bundles or the copy-report button — so the bundle
*is* the exfiltration moment. The redaction cluster was consolidated into the
shared `aurastitch-diagnostics::redact` module on 2026-10-17 (one
implementation, `basename_if_pathlike` as the single path-collapse primitive
behind hook + crash redaction; the keyword pass stays hook-only). Any
remaining ad-hoc redaction call sites (CLI args) are listed in `improvement_backlog.md`.

### 5.2 Hook execution

Covered in §3.4. Summary of the flow: preferences gate → `load_hooks_for_job`
→ per-hook `--version` probe (executes the binary) → pre stage → render →
post stage; every stage writes `context.*.json` and appends
`hook_events.jsonl`; failure semantics `fail_job`/`warn`; timeouts kill the
process group. The events and contexts are what support bundles carry — the
audit trail is the compensation for having no per-hook approval.

### 5.3 External editor round-trips

Files handed to editors: `handoff`/`export-layers` write rendered layers or
finals into project-adjacent directories and open them in the approved
editor; re-import (`roundtrip_reimport_*`) pulls files back from
`assets/roundtrip/` after the third-party process has written to them. Two
consequences: (1) once handed off, file *content* is under the editor's
control — the re-import path treats returning data as untrusted project
input, not as our own render, and a manifest only leads to files of its own
folder: layer, mask and bridge paths must be relative, without `..`, and a link
out of the folder is refused; the final output may lie elsewhere only when the
user names that file as the edited one; (2) the editor sees the user's working
directory layout. The desktop bridge command
(`roundtrip_layers_bridge_photoshop`, `integrations.rs:1302`) only
*generates* a JSX bridge file from the manifest — it does not execute
Photoshop itself; the human runs it. Names from the manifest are escaped as
string literals in that script.

---

## 6. How to verify — tests that lock each primitive

| Primitive | Test (file → test name) |
|---|---|
| Command classification completeness | `crates/aurastitch-tauri/src-tauri/src/ipc.rs` → `every_ipc_command_is_classified` (:1517), `every_tauri_command_attribute_is_classified` (:1476, source-tree walker, `#[cfg(test)]`-stripped), `no_orphan_classifications` (:1552), `policies_and_safe_list_are_disjoint` (:1184), uniqueness (:1196/:1209) |
| Call-site/policy symmetry | `ipc.rs` → `every_policy_has_matching_authorize_call_in_shell_source` (:1609, with the `cache_check` carve-out :1619), `every_authorize_call_targets_a_real_policy` (:1638) |
| Risk→grant mapping + baseline completeness | `ipc.rs` → `risk_levels_classify_grant_requirement` (:1663), `baseline_grants_cover_high_risk_capabilities` (:1674) |
| Per-window isolation / fail-closed | `ipc.rs` → `per_window_isolation_main_baseline_other_fail_closed` (:1748), `spawned_window_does_not_inherit_baseline_grants` (:2017), `authorize_rejects_when_grant_is_revoked` (:1695), `authorize_succeeds_for_low_risk_even_when_grant_revoked` (:1717), full matrix `every_capability_matrix_revoked_then_granted_in_non_main_window` (:1880) |
| Grant persistence / baseline immutability | `ipc.rs` → `window_grants_snapshot_roundtrip_restores_non_main` (:1791), `grant_snapshot_roundtrip_preserves_windows_and_main_baseline` (:1957), `apply_snapshot_cannot_alter_main_baseline` (:1992) |
| Capability enum coverage | `ipc.rs` → `all_capabilities_are_enumerated` (:1851) + compile-time `capability_exhaustiveness_guard` (:1834); desktop-flow spot check `ipc_policy_covers_dangerous_desktop_flows` (:2063) |
| Deletion-integrity typing | `crates/aurastitch-paths/src/lib.rs` → `auto_deletable_marker_impl_matrix` (:213), `safe_remove_dir_all_accepts_app_cache_path` (:180); intake: `crates/aurastitch-tauri/src-tauri/src/paths.rs` → `path_provenance_distinguishes_user_picked_and_internal_markers` (:122, includes URL rejection) |
| Hooks double opt-in | `crates/aurastitch-engine/tests/hooks_integration.rs` → `hooks_are_disabled_by_default_even_if_config_is_enabled` (:370); desktop acknowledgment gate: `crates/aurastitch-tauri/src-tauri/src/services/hooks.rs` → `hooks_runtime_enabled_requires_risk_acknowledgement` (:26) |
| Hook runner hardening | `engine/src/hooks.rs` → `hook_version_query_times_out_and_env_is_minimal` (:580, env allowlist asserted), `hook_work_dir_rejects_project_escape` (:669), `hook_version_query_drains_large_stdout_without_deadlock` (:643); event recording: `hooks_integration.rs` → `hooks_run_pre_and_post_and_record_events` (:160), `hook_spawn_failures_are_recorded_in_events` (:417), `hook_events_capture_reported_version` (:477); output purity: `hooks_do_not_change_output_hash_when_they_only_log` (:245) |
| External editor fingerprint (all launch paths; F1 closed) | CLI: `crates/aurastitch-cli/src/main.rs` → `external_editor_approval_rejects_unapproved_and_changed_fingerprint` (:16401); shared invariant: `crates/aurastitch-project/src/external_tools.rs` → `editor_launch_approval_rejects_unapproved_missing_and_changed_fingerprint` (:388); desktop launch: `commands/integrations.rs` → `validate_external_editor_launch_refuses_swapped_binary` (:1363) |
| Project hooks need their own switch | `src-tauri/src/settings.rs` → `managed_defaults_cannot_pre_set_security_class_preferences` and the default asserted there; `crates/aurastitch-engine/tests/hooks_integration.rs` for the scopes |
| Adapter files: the project only constrains | `crates/aurastitch-project/src/adapters.rs` → `a_project_cannot_choose_programs_arguments_or_allow_unverified_tools`, `a_project_can_forbid_unverified_tools_and_leave_the_choice_open`; end to end: `crates/aurastitch-pipeline/src/tests/adapters.rs` → `project_adapters_config_cannot_run_programs`; version comparison: `crates/aurastitch-plugins/src/lib.rs` → `version_pin_verification_is_token_safe_and_query_gated` |
| Received files | `crates/aurastitch-core/src/input_guard.rs` tests; `input.rs` → `jpeg2000_sizes_the_file_cannot_hold_are_refused`, `jpeg_xl_sizes_the_file_cannot_hold_are_refused`, `jpeg2000_box_lengths_cannot_overflow`, `a_device_is_not_an_image`; `raw/dng.rs` → `sizes_the_file_cannot_hold_are_refused_up_front`; `dng_opcodes.rs` → `offsets_near_the_end_of_the_address_space_are_errors` |
| Export manifests stay in their folder | `crates/aurastitch-roundtrip/src/manifest_paths.rs` tests; `crates/aurastitch-cli/tests/external_editor_roundtrip_cli_tests.rs` → `manifests_cannot_name_files_outside_their_folder` |
| C ABI handles | `crates/aurastitch-cabi/src/lib.rs` → `a_handle_can_be_used_and_freed_from_several_threads`, `freed_project_handle_fails_cleanly_and_last_error_clears_on_read` |
| Config-scope URL/scheme validation | `crates/aurastitch-tauri/src-tauri/src/commands/dialogs_system.rs` → `external_url_validation_allows_only_safe_schemes` (:320; URL-shaped intake rejection is also asserted inside the F2 read tests below) |
| Dialog-picked read enforcement (F2 closed) | `crates/aurastitch-tauri/src-tauri/src/commands/dialogs_system.rs` → `read_text_file_refuses_paths_not_picked_in_a_dialog` (:349), `read_text_file_accepts_dialog_picked_paths` (:370), `read_text_file_accepts_paths_stamped_by_the_save_dialog` (:404); registry: `src-tauri/src/dialog_picks.rs`; batch side: `commands/batch.rs` (`batch_builder_manifest_read` refuses unstamped paths, :879) |
| Crash report handling | `crates/aurastitch-diagnostics/src/crash.rs` → `write_read_prune_and_bundle_roundtrip` (:180, includes traversal-safe read assertions :206) |
| Bundle crash-backtrace redaction | `crates/aurastitch-diagnostics/src/redact.rs` (hoisted from the CLI, 2026-10-17) → `crash_report_paths_are_token_redacted_in_bundle_entries` (:249; machine tree basenamed, code locations + keyword-bearing frames + prose kept), `basename_if_pathlike_collapses_windows_separators` (:305), `hook_json_redaction_removes_paths_and_secrets` (:211), `hook_jsonl_redaction_preserves_jsonl_shape` (:229) |
| Bundle project.json redaction (GPS/asset refs) | `crates/aurastitch-diagnostics/src/redact.rs` → `redacted_project_drops_gps_and_basenames_asset_refs` (:318) |
| Seam-constraint sidecar in bundles | `crates/aurastitch-cli/src/main.rs` → `collect_seam_constraint_bundle_entries_includes_canonical_sidecar` (:4169; canonical only; constraint-free/unparsable projects contribute nothing) |
| Managed defaults layering | `crates/aurastitch-project/src/managed_config.rs` → `missing_managed_defaults_is_not_an_error` (:192), `invalid_managed_defaults_are_ignored_with_warning` (:204); desktop merge: `crates/aurastitch-tauri/src-tauri/src/settings.rs` → `managed_defaults_apply_when_settings_file_is_missing` (:835), `user_overrides_win_over_managed_defaults` (:967), security-class exclusion: `managed_defaults_cannot_pre_set_security_class_preferences` (:872) |
| Updater gate | Command-level behavior is covered by the settings default (`settings.rs:285-296` `auto_check=false`), the plugin-registration invariant noted in `app_runtime.rs:518-521`, and (since 2026-10-17, O4 closed) the gate itself: `crates/aurastitch-tauri/src-tauri/src/updater.rs` → `updates_check_gate_refuses_when_disabled` (asserts the shipped default is off AND the refusal fires) + `updates_check_gate_opens_when_enabled`; the gate is the extracted `updates_check_gate` used verbatim by the command, so test and command cannot drift |
| Asset-protocol viewer grants (F4) | `crates/aurastitch-tauri/src-tauri/src/app_runtime.rs` → `viewer_asset_scope_grant_policy` (pins the per-target-shape grant set: dir → dir recursive, JSON → file + parent recursive, raster → file only); static scope is config, not code — `tauri.conf.json` `app.security.assetProtocol.scope` is the reviewed artifact (`$HOME` + `$TEMP` only) |

Run the desktop shell suites with `cargo test -p aurastitch-tauri`; the
hook-engine suites with `cargo test -p aurastitch-engine --test
hooks_integration`.

---

## 7. Findings register (from this review)

Known gaps, in order of severity.

| ID | Severity | Finding |
|---|---|---|
| **F1** | **Medium — CLOSED 2026-10-15** | Desktop `validate_external_editor_launch` did not verify the stored `executable_sha256` at launch. **Closed:** launch validation is now the shared `aurastitch_project::external_tools::validate_editor_launch_approval` invariant (CLI + desktop delegate to it; swapped binaries refuse with the CLI's error). Tests: `validate_external_editor_launch_refuses_swapped_binary`, `editor_launch_approval_rejects_unapproved_missing_and_changed_fingerprint`. |
| **F2** | **Medium — CLOSED 2026-10-15** | `requires_user_path` is now enforced for the content-read-back class: the three native dialog commands stamp every returned path in a per-window session registry (`crates/aurastitch-tauri/src-tauri/src/dialog_picks.rs`), and `read_text_file` / `batch_builder_manifest_read` refuse unstamped paths. Survey of all 49 `requires_user_path` commands recorded per-command decisions (reads returning typed projections, launch/mutation commands, and write paths keep their existing controls). Tests: `read_text_file_refuses_paths_not_picked_in_a_dialog`, `read_text_file_accepts_dialog_picked_paths`, per-window isolation. |
| **F3** | **Low-Medium — CLOSED 2026-10-15** | `app.security.csp` (+ devCsp for Vite HMR) is configured per Tauri v2 guidance; the production dist bundle verified to mount with zero `securitypolicyviolation` events under the exact CSP string in Chromium. NOT yet verified in the native WKWebView shell (nonce-injected IPC bootstrap, `asset:` loads) — one-time `npm run tauri dev` smoke check recommended. |
| **F4** | **Low — CLOSED 2026-10-17 (narrowed + accepted)** | Asset-protocol scope was `$HOME/**` + seven redundant standard-dir variables, plus runtime widening to any viewer target's *parent* recursively. **Closed:** static scope narrowed to the behavior-preserving set (`$HOME/**` + `$TEMP/**` — every dropped variable is a `$HOME` subtree on all three platforms); widening made target-shape-derived and strictly tighter (dir targets: the dir itself; JSON manifests: file + parent recursive; raster: file only), pinned by `viewer_asset_scope_grant_policy`. Full verdict in §4.3: the static scope cannot shrink to nothing because in-window drag-drop/recent-file opens depend on it; the residual "renderer reads `$HOME` without IPC" exposure is an accepted product cost of the in-window viewer. |
| **F5** | **Low — CLOSED** | Dependencies were not checked. `deny.toml` + `cargo deny check` now cover advisories, licences and sources, and `rust-toolchain.toml` pins the toolchain. |
| **F6** | **Low-Medium — CLOSED 2026-10-15** | Security-class keys (`hooks.enabled`, `hooks.acknowledged_risks`, `updates.auto_check`, and since 2026-12-26 `hooks.allow_project_config`) are stripped from the managed JSON at the single load choke point — they can no longer be pre-set by a machine-level writer, never persist as user-override ghosts, and UI provenance shows `default`. Non-security managed defaults still merge; grants/approvals were never in the merge surface. Tests: `managed_defaults_cannot_pre_set_security_class_preferences`. |
| **F7** | **High — CLOSED 2026-12-26** | A project's `adapters.json` replaced the user's: it could name the program that a render or the plugin inventory starts and allow unverified versions. It now only constrains (§3.6). |
| **F8** | **Medium — CLOSED 2026-12-26** | Enabling hooks also ran those of every project opened. Project hooks now have their own switch, off by default (§3.4). |
| **F9** | **Medium — CLOSED 2026-12-26** | `as_project_free` rebuilt a `Box` from the handle and wrote to it without synchronisation, which is undefined behavior next to a running operation (§3.12). |
| **F10** | **Medium — CLOSED 2026-12-26** | JPEG 2000 and JPEG XL files were decoded at whatever size their header announced, and DNG buffers were allocated before the file was found too short (§3.11). |
| **F11** | **Low — CLOSED 2026-12-26** | A 64-bit box length in a JPEG 2000 file could overflow and panic; so could a DNG directory offset in builds with overflow checks (§3.11). |
| **F12** | **Medium — CLOSED 2026-12-26** | The paths in a layers or handoff manifest could lead to any file, which the reimport copied into the project (§5.3). |
| **F13** | **Low — CLOSED 2026-12-26** | The JPEG 2000 encoder's error log was freed before the codec that pointed to it. No message was seen to arrive in between; the log now lives longer than the codec. |
| **F14** | **Medium — CLOSED 2026-12-27** | Several readers of files named by a project, manifest or bundle did not check that they were ordinary files (§3.11). |
| **F15** | **Low — CLOSED 2026-12-27** | An image id that did not match its position in the project could stop the response-curve estimate with a panic; image positions are used now. |
| **F16** | **Low — CLOSED 2026-12-27** | `--redact-paths` left the paths of external patch layers, lens profile sources and metadata notes in the bundled project (§5.1). |
| **O1** | Note | Grant elevation (`grants_grant`) is not itself protected by the grant store (`ProjectMutation` risk never consults it, `ipc.rs:142-147`); the per-window model is accident-resistance, not renderer-containment. Documented as such in §3.1.2; the fix direction (grant elevation requiring an interactive confirmation outside IPC reach) is future work per `grants.rs:42-43`. |
| **O2** | Note | `requires_user_path` is enforced at runtime only for the commands that return file contents (F2). For the others it documents intent, and their own path checks apply (§3.1, §3.3). |
| **O3** | Note | Adapter pins compare the version a program reports, not a hash (§3.6) — weaker than the editor fingerprint model; a hash pin option would close the gap. |
| **O4** | Note — CLOSED 2026-10-17 | The updater's "refuse when disabled" branch had no dedicated test. Closed: the gate is extracted as `updates_check_gate` (`updater.rs`) and pinned by `updates_check_gate_refuses_when_disabled` (also asserts the shipped `auto_check` default is off) and `updates_check_gate_opens_when_enabled`; the module doc now carries the full updater-surface inventory (one command, one plugin registration, config-pinned endpoint/pubkey, no JS-side or background path). |
| **O5** | Note — CLOSED 2026-10-17 | Support-bundle redaction covered hook records only. Closed (layered): crash backtraces are path-redacted unconditionally in both bundle builders (token-wise, code locations kept, `crash_report_paths_are_token_redacted_in_bundle_entries`); `--redact-paths` project redaction now also basenames seam-constraint refs and drops `metadata.gps`; the failure-path minimal bundle keeps `project.json` verbatim by documented design (reproducibility) with the pre-share checklist as the compensating control (§5.1). Residual: captured CLI logs and render/report JSONs remain unredacted — checklist item (2). Post-close follow-through (2026-10-17): the redaction helper cluster was hoisted out of the CLI into the shared `crates/aurastitch-diagnostics/src/redact.rs` module (one implementation for hook/crash/project redaction; §5.1); remaining ad-hoc call sites (CLI args) are still open. |
