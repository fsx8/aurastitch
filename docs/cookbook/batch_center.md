# Batch Queue Workspace

App version: 0.1.0

Batch Queue Workspace is the desktop queue surface for batch lists, queue controls, lock recovery, and per-job troubleshooting.

## Open and Create Queues

- Open one or more existing `*.batch.json` / `*.aurastitch-batch` files.
- Dragging a batch list into the app or opening one from Recent Files routes directly into the Batch Queue workspace.
- Create a new empty batch queue file and save it to disk.

## Combine Lists

- Append adds new jobs from other lists while deduplicating by job identity.
- Merge combines lists with an explicit conflict policy (`keep`, `replace`, or `skip`).
- Combine reports are shown in-app so you can confirm what changed before running the queue.

## Queue Controls and Job Detail

- Run starts or resumes the selected queue.
- Pause stops starting new jobs; the job already in progress may still finish.
- Cancel requests cancellation; remaining jobs stay pending.
- Job detail shows logs, batch reports, run reports, output/artifact actions, and copy/export shortcuts for support handoff.

## Lock Conflicts and Read-Only Access

If a batch state lock is held by another instance, AuraStitch shows the lock owner info, offers a read-only inspection mode, and writes a machine-readable conflict record next to the state file.
