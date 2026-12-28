import {
  getPreviewRenderStatus,
  subscribePreviewRenderStatus,
} from "../../panoramaEditor/previewRenderStatus";

/** Calls `landed` when a preview that starts after now is there. One that runs
 * already was asked for before the change and does not show it. */
export function onNextPreview(landed: (failed: boolean) => void): () => void {
  let running = getPreviewRenderStatus().inFlight;
  let begun = false;
  const stop = subscribePreviewRenderStatus((status) => {
    if (status.inFlight > running) begun = true;
    else if (status.inFlight < running && begun) {
      stop();
      landed(status.lastError !== null);
    }
    running = status.inFlight;
  });
  return stop;
}
