// Canonical job `kind` strings emitted by the Rust backend
// (`src-tauri/src/main.rs`, `state.jobs.start_job(app, "<kind>", ...)`).
//
// Keep in sync with the backend: the previous ad-hoc string lists here
// ("align", "create", "render", ...) never matched a real backend kind, which
// silently disabled alignment-failure warnings, render-running gates, and the
// recent-outputs badge.
export const JOB_KINDS = {
  alignImages: "align_images",
  optimize: "optimize",
  closerSearch: "closer_search",
  createPanorama: "create_panorama",
  snapshotExport: "snapshot_export",
  exportBottomFace: "export_bottom_face",
  batchQueueRun: "batch_queue_run",
  hooksTest: "hooks_test",
  externalToolsHandoff: "external_tools_handoff",
} as const;

/**
 * Job kinds that persist a camera solution into the session project when
 * they succeed (the Optimizer panel's `optimizer_run` is the align
 * solve+persist stage reused), so `useJobEvents` pulls
 * the updated project state (`solution_stale` clears, the PE/dock/panel
 * refetch) exactly as it does for an align job.
 */
export const ALIGN_JOB_KINDS: string[] = [
  JOB_KINDS.alignImages,
  JOB_KINDS.optimize,
  JOB_KINDS.closerSearch,
];

/** Job kinds that produce a rendered output. */
export const RENDER_JOB_KINDS: string[] = [
  JOB_KINDS.createPanorama,
  JOB_KINDS.snapshotExport,
  JOB_KINDS.exportBottomFace,
];

export function isAlignJobKind(kind: string): boolean {
  return ALIGN_JOB_KINDS.includes(kind);
}

export function isRenderJobKind(kind: string): boolean {
  return RENDER_JOB_KINDS.includes(kind);
}
