import React from "react";
import { appInvoke } from "../../runtime";
import { useAsyncErrorHandler } from "../../../lib/useAsyncErrorHandler";
import type {
  HooksPreviewReport,
  HooksStatusResponse,
  HooksValidationReport,
} from "./types";

export function useHooksSettingsController(args: {
  projectPath: string | null;
  onSave: () => Promise<void>;
  onError: (message: string | null) => void;
}) {
  const { projectPath, onSave, onError } = args;
  const { runAsync } = useAsyncErrorHandler(onError);
  const [status, setStatus] = React.useState<HooksStatusResponse | null>(null);
  const [preview, setPreview] = React.useState<HooksPreviewReport | null>(null);
  const [validation, setValidation] = React.useState<HooksValidationReport | null>(null);
  const [stage, setStage] = React.useState<"pre" | "post">("pre");
  const [busy, setBusy] = React.useState<string | null>(null);

  const refresh = React.useCallback(async () => {
    const next = await runAsync(
      () => appInvoke<HooksStatusResponse>("hooks_status"),
      { clear: false }
    );
    if (next) setStatus(next);
  }, [runAsync]);

  React.useEffect(() => {
    void refresh();
  }, [projectPath, refresh]);

  const saveAndRefresh = React.useCallback(async () => {
    const saved = await runAsync(async () => {
      await onSave();
      await refresh();
      return true;
    });
    return !!saved;
  }, [onSave, refresh, runAsync]);

  const openPath = React.useCallback(
    async (path: string | null | undefined) => {
      if (!path) return;
      await runAsync(() => appInvoke("open_path", { path }), { clear: false });
    },
    [runAsync]
  );

  const validatePath = React.useCallback(
    async (path: string | null | undefined) => {
      if (!path) return;
      setBusy(path);
      setValidation(null);
      try {
        const report = await runAsync(
          () => appInvoke<HooksValidationReport>("hooks_validate_config", { path }),
          { clear: false }
        );
        if (report) setValidation(report);
      } finally {
        setBusy(null);
      }
    },
    [runAsync]
  );

  const previewTest = React.useCallback(async () => {
    setBusy("preview");
    setPreview(null);
    try {
      const saved = await saveAndRefresh();
      if (!saved) return;
      const report = await runAsync(
        () => appInvoke<HooksPreviewReport>("hooks_preview_test", { stage }),
        { clear: false }
      );
      if (report) setPreview(report);
    } finally {
      setBusy(null);
    }
  }, [runAsync, saveAndRefresh, stage]);

  const runTest = React.useCallback(async () => {
    setBusy("run");
    try {
      const saved = await saveAndRefresh();
      if (!saved) return;
      await runAsync(() => appInvoke<string>("job_start_hooks_test", { stage }), {
        clear: false,
      });
    } finally {
      setBusy(null);
    }
  }, [runAsync, saveAndRefresh, stage]);

  return {
    status,
    preview,
    validation,
    stage,
    setStage,
    busy,
    openPath,
    validatePath,
    previewTest,
    runTest,
  };
}
