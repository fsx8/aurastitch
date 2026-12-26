# Release runbook

> **Distribution model (2026-10-03): local-only.** The app is installed from
> local builds — see
> `docs/release/LOCAL_PUBLISH.md` (repo root). No signing, notarization, or
> update server is involved; the updater plugin stays in the codebase but is
> dormant (`preferences.updates.auto_check` defaults to false). Everything
> below this note describes the **tag-triggered public-release machinery**,
> which is kept documented but is not part of the current flow — see the
> appendix.

## Appendix: if ever publishing publicly

How to cut a public AuraStitch release with the existing automation:
`.github/workflows/release.yml` (tag `v*` → **draft** GitHub release with
installers + updater artifacts); publishing is always a human step.

### One-time / per-machine setup

1. **Updater signing keypair**: generate it with a non-empty password into the
   git-ignored `crates/aurastitch-tauri/.updater-key/` and put the public key
   into `src-tauri/tauri.conf.json` → `plugins.updater.pubkey`.
   - Back the private key up and set the repository secrets
     `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
   - Losing key and password breaks updates for installed apps for good: they
     pin the public key.
2. **Apple Developer Program** (macOS signing + notarization): enroll, then
   set repo secrets `APPLE_CERTIFICATE` (+`_PASSWORD`), `APPLE_SIGNING_IDENTITY`
   ("Developer ID Application: …"), `APPLE_ID`, `APPLE_PASSWORD`
   (app-specific password), `APPLE_TEAM_ID`. Without these secrets the draft
   ships **unsigned** macOS builds (fine for testing; not for distribution —
   Gatekeeper will warn).
3. **Windows Trusted Signing — decision point:** either enroll
   in Azure Trusted Signing and wire the signing step (the section below
   documents the shape), or accept the documented exception: Windows
   builds ship unsigned with SmartScreen guidance in the release notes. The
   release workflow currently ships unsigned Windows installers; add the
   signing step when the identity exists.

### Cutting a release

1. Bump `src-tauri/tauri.conf.json` `version`, then run
   `pnpm run sync-version` inside `crates/aurastitch-tauri/` (keeps
   `package.json` in lockstep) and commit both.
2. Tag and push: `git tag v<version> && git push origin v<version>`
   (release.yml also supports `workflow_dispatch` for dry runs).
3. Wait for the three build jobs (macOS aarch64 + x86_64, Windows, Linux).
   All artifacts attach to a **draft** release; updater artifacts
   (`latest.json` + `.sig` files) come from `createUpdaterArtifacts`.
4. **Verify before publishing** (humans stay in the loop):
   - installers launch (per `crates/aurastitch-tauri/OS_INTEGRATION.md`'s
     release QA script, at least one OS);
   - macOS signed builds pass quarantine: `xattr -l <app>` shows no
     "unsigned" complaint after `spctl -a -vv <app>`;
   - `latest.json` on the draft points at the new artifacts and its
     `pubkey` matches `tauri.conf.json`.
5. Publish the draft. The updater endpoint
   (`plugins.updater.endpoints` in `tauri.conf.json`,
   `https://releases.aurastitch.dev/latest.json`) must serve the published
   `latest.json` — hosting for that URL is not set up; until it exists, in-app update checks report a
   network error, which is why the preference ships off.

### Windows Trusted Signing shape (when enrolled)

Azure Trusted Signing signs via `signtool` with an Azure identity — wire a
pre-build step that authenticates (`az login` service principal in secrets)
and add `bundle.windows.certificateThumbprint` / `timestampUrl` to
`tauri.conf.json` (schema-validated), or a Tauri v2 `signCommand` wrapper
calling `signtool sign` with the Trusted Signing `--dlib`. Keep it in
release.yml env, not committed credentials.

### Known caveats

- `createUpdaterArtifacts: true` means **any** bundled build needs the
  signing key env (local `tauri build` too). `tauri dev` and plain
  `pnpm run build` (frontend only) are unaffected.
- Linux deb/rpm build on ubuntu-24.04 (the supported set in `OS_INTEGRATION.md`). Jammy 22.04 is best-effort — the webkitgtk-smoke container
  leg is the verdict mechanism; add a jammy container leg here if a jammy deb
  is ever needed.
- The updater plugin is the application's only Tauri plugin, isolated in
  `src-tauri/src/updater.rs`; do not register plugins elsewhere.
