/**
 * Shared "a full-frame preview render is running" signal.
 *
 * The Panorama Editor's full-frame fetch (`editor_render_preview`) is a
 * complete stitch at output size (multi-minute in debug builds) that used to
 * run with zero UI feedback: the Preview panel's button stayed enabled, the
 * editor canvas stayed blank, and the frame simply "popped in" when done.
 *
 * This module is the tiny ref-counted pub/sub both surfaces subscribe to:
 * the editor window shows a "Rendering preview…" overlay over the canvas,
 * and the Preview panel shows an inline status + disables its button while a
 * render is in flight, surfacing the backend error when one fails.
 *
 * Deliberately NOT a job-center job: these fetches are short-lived editor UI
 * state (best-effort, callers intentionally swallow "no preview yet" errors
 * during normal browsing), not user-started render jobs with cancel/back-
 * ground semantics. Converting them would change the editor data flow.
 */

export type PreviewRenderStatus = {
  /** Number of in-flight full-frame preview renders (compat/settle fetches). */
  inFlight: number;
  /** `performance.now()` of the oldest in-flight render, or null. */
  startedAt: number | null;
  /** Backend error text from the most recent failed render, or null. */
  lastError: string | null;
  /** Renders finished without an error so far. */
  finished: number;
};

let status: PreviewRenderStatus = { inFlight: 0, startedAt: null, lastError: null, finished: 0 };
const listeners = new Set<(status: PreviewRenderStatus) => void>();

function emit(): void {
  for (const listener of listeners) listener(status);
}

export function getPreviewRenderStatus(): PreviewRenderStatus {
  return status;
}

export function subscribePreviewRenderStatus(
  listener: (status: PreviewRenderStatus) => void,
): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Producer (PeCanvas): called just before each `editor_render_preview`. */
export function beginPreviewRender(): void {
  status = {
    inFlight: status.inFlight + 1,
    startedAt: status.startedAt ?? performance.now(),
    // A new attempt invalidates the previous failure.
    lastError: null,
    finished: status.finished,
  };
  emit();
}

/** Producer (PeCanvas): called when one fetch settles (error text or null). */
export function endPreviewRender(error?: string | null): void {
  const inFlight = Math.max(0, status.inFlight - 1);
  status = {
    inFlight,
    startedAt: inFlight > 0 ? status.startedAt : null,
    lastError: error ? error : status.lastError,
    finished: status.finished + (error ? 0 : 1),
  };
  emit();
}
