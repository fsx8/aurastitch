import React from "react";
import type { DialogApi } from "../../components/dialogs/useDialogs";
import type { AddPhotosPolicy } from "../addPhotosPolicy";
import { appInvoke, appOnCurrentWindowDragDrop, hasDesktopRuntime } from "../runtime";
import type { BatchListDetailResponse, OpenPathPlanResponse, ProjectStateResponse } from "../types";

type DropHandlingDialogs = Pick<DialogApi, "confirm">;

type UseProjectDropHandlingArgs = {
  dialogs: DropHandlingDialogs;
  tr: (key: string) => string;
  pathsText: string;
  stateRef: React.MutableRefObject<ProjectStateResponse | null>;
  loadBatchListDetails: (paths: string[]) => Promise<{
    details: BatchListDetailResponse[];
    failures: { result: PromiseRejectedResult; path: string }[];
  }>;
  applyProjectState: (state: ProjectStateResponse) => void;
  setError: (message: string | null) => void;
  setSelectedImageIds: (value: Set<number>) => void;
  setBatchListDetails: (value: BatchListDetailResponse[]) => void;
  setPathsText: (value: string) => void;
  setTab: (tab: "source_images" | "batch_stitcher") => void;
  setDropActive: (value: boolean) => void;
  addPolicyRef: React.RefObject<AddPhotosPolicy>;
};

function mergePaths(existing: string, added: string[]) {
  const current = existing
    .split("\n")
    .map((value) => value.trim())
    .filter((value) => value.length > 0);
  return Array.from(new Set([...current, ...added])).join("\n");
}

export function useProjectDropHandling({
  dialogs,
  tr,
  pathsText,
  stateRef,
  loadBatchListDetails,
  applyProjectState,
  setError,
  setSelectedImageIds,
  setBatchListDetails,
  setPathsText,
  setTab,
  setDropActive,
  addPolicyRef,
}: UseProjectDropHandlingArgs) {
  const addPathsToProject = React.useCallback(
    async (paths: string[]) => {
      setError(null);
      try {
        setBatchListDetails([]);
        const existingImageCount = stateRef.current?.project?.images?.length ?? 0;
        const policy = addPolicyRef.current;
        const keepExisting =
          existingImageCount > 0 && !policy
            ? await dialogs.confirm({
                title: tr("Keep existing alignment?"),
                message: tr(
                  "This locks current images so newly imported images are aligned on top without moving the existing panorama.",
                ),
                confirmText: tr("Keep alignment"),
                cancelText: tr("Re-align all"),
                defaultAction: "confirm",
              })
            : false;
        const projectState = await appInvoke<ProjectStateResponse>("project_add_images", {
          paths,
          keep_existing_alignment: keepExisting,
        });
        applyProjectState(projectState);
        setSelectedImageIds(new Set());
        if (policy) policy.added(projectState);
        else if (projectState.project.images.length > 0) {
          setTab("source_images");
        }
      } catch (error) {
        setError(String(error));
      }
    },
    [
      addPolicyRef,
      applyProjectState,
      dialogs,
      setBatchListDetails,
      setError,
      setSelectedImageIds,
      setTab,
      stateRef,
      tr,
    ],
  );

  const handleDroppedPaths = React.useCallback(
    async (paths: string[]) => {
      const plan = await appInvoke<OpenPathPlanResponse>("app_plan_open_paths", { paths });
      const issues: string[] = [];

      if (plan.project_paths.length > 0) {
        await Promise.all(
          plan.project_paths.map((path) => appInvoke("app_open_path_in_new_window", { path })),
        );
      }
      if (plan.viewer_paths.length > 0) {
        await Promise.all(
          plan.viewer_paths.map((path) => appInvoke("app_open_path_in_new_window", { path })),
        );
      }
      if (plan.batch_lists.length > 0) {
        const { failures } = await loadBatchListDetails(
          plan.batch_lists.map((entry) => entry.path),
        );
        if (failures.length > 0) {
          setError(
            failures.map(({ path, result }) => `${path}: ${String(result.reason)}`).join("\n"),
          );
        }
        setTab("batch_stitcher");
      }
      if (plan.image_paths.length > 0) {
        setPathsText(mergePaths(pathsText, plan.image_paths));
        await addPathsToProject(plan.image_paths);
      }
      if (plan.errors.length > 0) {
        issues.push(...plan.errors);
      }
      if (plan.unsupported_paths.length > 0) {
        issues.push(`Unsupported dropped files: ${plan.unsupported_paths.join(", ")}`);
      }
      if (issues.length > 0) {
        setError(issues.join("\n"));
      }
    },
    [addPathsToProject, loadBatchListDetails, pathsText, setError, setPathsText, setTab],
  );

  const onDrop = React.useCallback(
    (event: React.DragEvent) => {
      event.preventDefault();
      event.stopPropagation();
      setDropActive(false);
      setError(null);
      const paths = Array.from(event.dataTransfer.files)
        .map((file: File & { path?: string }) => (typeof file.path === "string" ? file.path : null))
        .filter((value): value is string => !!value);

      if (paths.length === 0) {
        setError(
          "No file paths received from drop. (This works in the Tauri app, not a regular browser.)",
        );
        return;
      }

      void handleDroppedPaths(paths).catch((error) => setError(String(error)));
    },
    [handleDroppedPaths, setDropActive, setError],
  );

  const dropHandlerRef = React.useRef(handleDroppedPaths);
  React.useEffect(() => {
    dropHandlerRef.current = handleDroppedPaths;
  }, [handleDroppedPaths]);
  React.useEffect(() => {
    if (!hasDesktopRuntime()) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void appOnCurrentWindowDragDrop(({ payload }) => {
      if (disposed) return;
      setDropActive(payload.type === "enter" || payload.type === "over");
      if (payload.type === "drop") {
        setError(null);
        void dropHandlerRef.current(payload.paths).catch((error) => setError(String(error)));
      }
    })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch((error) => {
        if (!disposed) setError(String(error));
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [setDropActive, setError]);

  const onDragEnter = React.useCallback(() => {
    setDropActive(true);
  }, [setDropActive]);

  const onDragOver = React.useCallback(
    (event: React.DragEvent) => {
      event.preventDefault();
      setDropActive(true);
    },
    [setDropActive],
  );

  const onDragLeave = React.useCallback(() => {
    setDropActive(false);
  }, [setDropActive]);

  return {
    addPathsToProject,
    handleDroppedPaths,
    onDragEnter,
    onDragOver,
    onDragLeave,
    onDrop,
  };
}
