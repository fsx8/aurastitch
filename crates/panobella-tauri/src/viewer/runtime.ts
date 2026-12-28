import viewerSource from "../../../panobella-cli/assets/web_viewer/viewer.js?raw";
import viewerStyle from "../../../panobella-cli/assets/web_viewer/style.css?raw";
import viewerTheme from "../../../panobella-cli/assets/web_viewer/theme.css?raw";

type ViewerInstance = {
  destroy?: () => void;
  toggleFullscreen?: () => Promise<void>;
};

export type PanobellaViewerRuntime = {
  create: (opts: Record<string, unknown>) => Promise<ViewerInstance>;
};

let runtimePromise: Promise<PanobellaViewerRuntime> | null = null;

function ensureViewerStyles() {
  if (document.getElementById("panobella-standalone-viewer-style")) {
    return;
  }
  const style = document.createElement("style");
  style.id = "panobella-standalone-viewer-style";
  style.textContent = `${viewerStyle}\n${viewerTheme}`;
  document.head.appendChild(style);
}

export async function loadPanobellaViewerRuntime(): Promise<PanobellaViewerRuntime> {
  if (runtimePromise) {
    return runtimePromise;
  }

  ensureViewerStyles();
  const blob = new Blob([viewerSource], { type: "text/javascript" });
  const blobUrl = URL.createObjectURL(blob);
  runtimePromise = import(/* @vite-ignore */ blobUrl)
    .then((mod) => mod.PanobellaViewer as PanobellaViewerRuntime)
    .finally(() => URL.revokeObjectURL(blobUrl));
  return runtimePromise;
}
