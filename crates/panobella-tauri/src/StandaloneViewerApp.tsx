import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTr } from "./i18n";
import { appInvoke, appOnCurrentWindowDragDrop } from "./runtime";
import { useAppTheme } from "./theme";
import { loadPanobellaViewerRuntime } from "./viewer/runtime";
import {
  resolveViewerOpenRequest,
  STANDALONE_VIEWER_LIMITATIONS,
  STANDALONE_VIEWER_SUPPORTED_INPUTS,
  isViewerI18nError,
  type ViewerOpenRequest,
} from "./viewer/support";

type ViewerInstance = {
  destroy?: () => void;
};

type Props = {
  initialPath?: string | null;
};

type RecentFileEntry = {
  path: string;
  kind: "none" | "project" | "viewer" | "batch_list" | "unsupported";
};

function firstDroppedPath(files: FileList | File[] | null | undefined): string | null {
  if (!files) {
    return null;
  }
  const list = Array.from(files);
  for (const file of list) {
    const candidate = (file as File & { path?: string }).path;
    if (typeof candidate === "string" && candidate.trim()) {
      return candidate.trim();
    }
  }
  return null;
}

export default function StandaloneViewerApp({ initialPath = null }: Props) {
  const tr = useTr();
  useAppTheme();

  const mountRef = useRef<HTMLDivElement | null>(null);
  const viewerRef = useRef<ViewerInstance | null>(null);
  const initialOpenRef = useRef<string | null>(null);
  const [loading, setLoading] = useState<boolean>(!!initialPath);
  const [error, setError] = useState<string | null>(null);
  const [activeRequest, setActiveRequest] = useState<ViewerOpenRequest | null>(null);
  const [activePath, setActivePath] = useState<string | null>(initialPath);
  const [isDragActive, setIsDragActive] = useState(false);
  const [recentFiles, setRecentFiles] = useState<RecentFileEntry[]>([]);

  const refreshRecentFiles = useCallback(async () => {
    try {
      const all = await appInvoke<RecentFileEntry[]>("app_get_recent_files");
      setRecentFiles(all.filter((entry) => entry.kind === "viewer"));
    } catch {
      setRecentFiles([]);
    }
  }, []);

  const openInput = useCallback(
    async (path: string) => {
      setLoading(true);
      setError(null);

      try {
        const request = await resolveViewerOpenRequest(path);
        const runtime = await loadPanobellaViewerRuntime();
        viewerRef.current?.destroy?.();
        if (mountRef.current) {
          mountRef.current.innerHTML = "";
        }

        const opts =
          request.kind === "tour"
            ? {
                container: mountRef.current,
                tourConfig: request.tourConfig,
                tourConfigUrl: request.tourConfigUrl,
              }
            : {
                container: mountRef.current,
                sceneConfig: request.sceneConfig,
                sceneConfigUrl: request.sceneConfigUrl,
              };
        viewerRef.current = await runtime.create(opts);
        setActiveRequest(request);
        setActivePath(path);
        await appInvoke("app_mark_recent_file", { path, kind: "viewer" }).catch(() => {});
        await refreshRecentFiles();
      } catch (e) {
        viewerRef.current?.destroy?.();
        viewerRef.current = null;
        if (mountRef.current) {
          mountRef.current.innerHTML = "";
        }
        setActiveRequest(null);
        setActivePath(null);
        if (isViewerI18nError(e)) {
          setError(tr(e.key, e.vars));
        } else {
          setError(e instanceof Error ? e.message : String(e));
        }
      } finally {
        setLoading(false);
      }
    },
    [refreshRecentFiles, tr],
  );

  useEffect(() => {
    if (!activePath) {
      return;
    }
    const syncTarget = () =>
      appInvoke("app_register_session_target", { path: activePath, kind: "viewer" }).catch(
        () => {},
      );
    void syncTarget();
    const timer = window.setInterval(syncTarget, 15000);
    return () => window.clearInterval(timer);
  }, [activePath]);

  useEffect(() => {
    if (!initialPath || initialOpenRef.current === initialPath) {
      return;
    }
    initialOpenRef.current = initialPath;
    void openInput(initialPath);
  }, [initialPath, openInput]);

  useEffect(() => {
    void refreshRecentFiles();
  }, [refreshRecentFiles]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;

    appOnCurrentWindowDragDrop((event) => {
      if (disposed) {
        return;
      }
      if (event.payload.type === "over") {
        setIsDragActive(true);
        return;
      }
      if (event.payload.type === "drop") {
        setIsDragActive(false);
        const [firstPath] = event.payload.paths;
        if (firstPath) {
          void openInput(firstPath);
        }
        return;
      }
      setIsDragActive(false);
    })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {
        unlisten = null;
      });

    return () => {
      disposed = true;
      if (unlisten) {
        unlisten();
      }
      viewerRef.current?.destroy?.();
      viewerRef.current = null;
    };
  }, [openInput]);

  const onDrop = useCallback(
    (event: React.DragEvent<HTMLDivElement>) => {
      event.preventDefault();
      setIsDragActive(false);
      const path = firstDroppedPath(event.dataTransfer?.files);
      if (path) {
        void openInput(path);
        return;
      }
      setError(
        tr(
          "No file paths arrived with the drop. In the packaged app, drag-and-drop supplies local paths directly.",
        ),
      );
    },
    [openInput, tr],
  );

  const statusLabel = useMemo(() => {
    if (loading) {
      return tr("Opening viewer input...");
    }
    if (activeRequest) {
      return `${activeRequest.title} - ${tr(activeRequest.subtitle_key)}`;
    }
    return tr("Drop a panorama or launch Panobella with a viewer input path.");
  }, [activeRequest, loading, tr]);

  return (
    <div className="standalone-viewer-page">
      <div className="standalone-viewer-sidebar">
        <div>
          <div className="standalone-viewer-kicker">{tr("Standalone Viewer")}</div>
          <h1>{tr("Panobella Viewer")}</h1>
          <p className="standalone-viewer-copy">{statusLabel}</p>
          {activeRequest ? (
            <div className="standalone-viewer-chip" aria-label="viewer-active-source">
              {activeRequest.kind === "tour" ? tr("Tour bundle") : tr("Panorama scene")}
            </div>
          ) : null}
        </div>

        {error ? (
          <div className="standalone-viewer-panel standalone-viewer-panel-error" role="alert">
            {error}
          </div>
        ) : null}

        <div className="standalone-viewer-panel">
          <h2>{tr("Supported Inputs")}</h2>
          <ul>
            {STANDALONE_VIEWER_SUPPORTED_INPUTS.map((item) => (
              <li key={item}>{tr(item)}</li>
            ))}
          </ul>
        </div>

        <div className="standalone-viewer-panel">
          <h2>{tr("Compatibility Notes")}</h2>
          <ul>
            {STANDALONE_VIEWER_LIMITATIONS.map((item) => (
              <li key={item}>{tr(item)}</li>
            ))}
          </ul>
        </div>

        {recentFiles.length > 0 ? (
          <div className="standalone-viewer-panel">
            <h2>{tr("Recent Panoramas")}</h2>
            <ul>
              {recentFiles.map((entry) => (
                <li key={entry.path}>
                  <button onClick={() => void openInput(entry.path)}>{entry.path}</button>
                </li>
              ))}
            </ul>
          </div>
        ) : null}
      </div>

      <div
        className={`standalone-viewer-stage${isDragActive ? " is-drag-active" : ""}`}
        onDragEnter={() => setIsDragActive(true)}
        onDragOver={(event) => {
          event.preventDefault();
          setIsDragActive(true);
        }}
        onDragLeave={() => setIsDragActive(false)}
        onDrop={onDrop}
        aria-label={tr("Viewer drop zone")}
        data-testid="viewer-drop-zone"
      >
        <div ref={mountRef} className="standalone-viewer-canvas-mount" />
        <div
          className="standalone-viewer-overlay"
          hidden={!!activeRequest && !loading && !isDragActive}
        >
          <div className="standalone-viewer-overlay-card">
            <strong>{tr("Drag a panorama here")}</strong>
            <span>{tr("Open a local equirect image, viewer bundle, or deep-zoom manifest.")}</span>
          </div>
        </div>
      </div>
    </div>
  );
}
