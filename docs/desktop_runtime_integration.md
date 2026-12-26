# Desktop Runtime Integration

This note captures the desktop resource/runtime behavior (cache and scratch defaults, sleep inhibition, GPU selection, batch single-instance lock).

## Cache and scratch defaults

- User settings can override both cache and scratch directories from the desktop Preferences panel.
- Without overrides, AuraStitch uses the platform cache location from `directories-next`.
- Scratch defaults to a `scratch/` subdirectory inside the platform cache root.
- The desktop final-render flow preflights output, cache, and scratch locations before work starts.

## Sleep prevention

- Desktop final renders acquire a best-effort sleep inhibitor while the job is running.
- The inhibitor is released automatically when the render completes, fails, or is canceled.
- No elevated permissions are required; AuraStitch uses platform-native user-session mechanisms (`caffeinate`, `systemd-inhibit`, or `SetThreadExecutionState`).

## GPU device selection

- Preferences support `Auto`, `CPU only`, and `Specific device` modes.
- The desktop app lists detectable adapters and still allows pasting a device id manually.
- Final-render job details surface the selected GPU device or the fallback reason when GPU warp is not used.

## Batch multi-instance behavior

- Batch state files are protected by a lock file to avoid duplicate cross-instance claims.
- Shared-cache batch runs are expected to use one cache root and separate job output directories.
- Per-job logs and reports remain isolated inside each job output directory.
- Dropping multiple batch lists into the desktop app keeps every valid queue visible in the inspector and reports invalid lists inline.
- If a batch list is recovered from a temp or backup snapshot after an interrupted save, the desktop batch inspector surfaces that recovery note.
