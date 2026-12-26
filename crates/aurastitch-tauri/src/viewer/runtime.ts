import viewerSource from "../../../aurastitch-cli/assets/web_viewer/viewer.js?raw";
import viewerStyle from "../../../aurastitch-cli/assets/web_viewer/style.css?raw";
import viewerTheme from "../../../aurastitch-cli/assets/web_viewer/theme.css?raw";

type ViewerInstance = {
  destroy?: () => void;
  toggleFullscreen?: () => Promise<void>;
};

export type AuraViewerRuntime = {
  create: (opts: Record<string, unknown>) => Promise<ViewerInstance>;
};

let runtimePromise: Promise<AuraViewerRuntime> | null = null;

function ensureViewerStyles() {
  if (document.getElementById("aurastitch-standalone-viewer-style")) {
    return;
  }
  const style = document.createElement("style");
  style.id = "aurastitch-standalone-viewer-style";
  style.textContent = `${viewerStyle}\n${viewerTheme}`;
  document.head.appendChild(style);
}

export async function loadAuraViewerRuntime(): Promise<AuraViewerRuntime> {
  if (runtimePromise) {
    return runtimePromise;
  }

  ensureViewerStyles();
  const blob = new Blob([viewerSource], { type: "text/javascript" });
  const blobUrl = URL.createObjectURL(blob);
  runtimePromise = import(/* @vite-ignore */ blobUrl)
    .then((mod) => mod.AuraStitchViewer as AuraViewerRuntime)
    .finally(() => URL.revokeObjectURL(blobUrl));
  return runtimePromise;
}
