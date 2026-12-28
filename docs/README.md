# Documentation

New here? The [main README](../README.md) shows what AuraStitch does and how to
run it.

## Use it

- [Command line](cli.md): every common task with an example.
- [Cookbook](cookbook/README.md): the desktop app, one page per workspace. The
  app shows the same pages in its help.
- [Output formats](output_formats.md): file types, bit depth, compression,
  metadata, layers.
- [Color management](color_management.md)
- [Build and install the app on your own computer](release/LOCAL_PUBLISH.md)

## Work with other programs

- [Projects of PanoTools, PTGui and Hugin](interop_pto.md)
- [Layers and round trips to an editor](interop_layers_roundtrip.md)
- [Lens profiles](interop_lens_profiles.md)
- [What works with what](compatibility/compatibility_matrix.md)

## Automate it

- [Hooks before and after a render](automation_hooks.md)
- [Running in a container](headless_container.md)
- [Batch list format](batch_list_format_v1.md)
- [Settings for many computers](managed_configuration.md)
- [Video and frame sequences](video_stitching_pipeline.md)

## Work on it

- [Contributing](../CONTRIBUTING.md): from a clone to a merged change.
- [Developer setup](dev.md): build, run and test.
- [Architecture](architecture.md): how the code fits together and where to look.
- [Decisions](../DECISIONS.md): why larger things are the way they are.
- [Open work](../improvement_backlog.md) and [larger plans](../epics/README.md)
- [Regression pictures](../crates/aurastitch-tests/README.md) and the
  [real-photo corpus](../corpus/README.md)
- [Desktop app](../crates/aurastitch-tauri/README.md), its
  [translations](../crates/aurastitch-tauri/LOCALIZATION.md) and
  [how it uses the system](desktop_runtime_integration.md)
- [Threat model](security/threat_model.md): what the app treats as untrusted.
- [How a release is made](release/RELEASING.md)
- [Release checklist](compatibility/validation_checklist.md)
- `AGENTS.md` in the repository root holds dense notes for coding agents: commands,
  rules that must not break, and traps.

## Terms

- [Licence](../LICENSE): AGPL-3.0-or-later
- [Third-party notices](reference/third_party_notices.md)
