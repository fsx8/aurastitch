import { appInvoke } from "../../../app/runtime";
import React from "react";
import { PhotometricTab } from "./PhotometricTab";
import {
  clampRollingShutter,
  defaultOptimizeDraft,
  errorMessage,
} from "./photometric/utils";
import type {
  AuraProjectV1,
  PhotometricSettingsV1,
  ProjectOptimizeV1,
  ProjectStateResponse,
} from "../../../app/types";
import { useProjectTabBindings } from "./useProjectTabBindings";

export function PhotometricTabContainer(props: { embedded?: boolean; hideTitle?: boolean }) {
  const { state, applyProjectState, setError, onHelp } = useProjectTabBindings("tab.photometric");
  const [draft, setDraft] = React.useState<PhotometricSettingsV1 | null>(null);
  const [optDraft, setOptDraft] = React.useState<ProjectOptimizeV1 | null>(null);

  React.useEffect(() => {
    if (!state) return;
    setDraft(state.project.photometric);
  }, [state]);

  React.useEffect(() => {
    if (!state) return;
    setOptDraft(state.project.optimize ?? defaultOptimizeDraft());
  }, [state]);

  const save = React.useCallback(async () => {
    if (!draft || !optDraft) return;
    try {
      await appInvoke<ProjectStateResponse>("project_set_photometric", { settings: draft });
      const nextState = await appInvoke<ProjectStateResponse>("project_set_optimize", {
        settings: clampRollingShutter(optDraft),
      });
      applyProjectState(nextState);
    } catch (error: unknown) {
      setError(errorMessage(error));
    }
  }, [applyProjectState, draft, optDraft, setError]);

  const autoDetectBrackets = React.useCallback(async () => {
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_auto_detect_brackets");
      applyProjectState(nextState);
    } catch (error: unknown) {
      setError(errorMessage(error));
    }
  }, [applyProjectState, setError]);

  if (!state || !draft || !optDraft) return null;

  return (
      <PhotometricTab
        embedded={props.embedded}
        hideTitle={props.hideTitle}
        project={state.project as AuraProjectV1}
      draft={draft}
      setDraft={(value) =>
        setDraft((prev) => (typeof value === "function" ? value(prev!) : value))
      }
      optDraft={optDraft}
      setOptDraft={(value) =>
        setOptDraft((prev) => (typeof value === "function" ? value(prev!) : value))
      }
      onHelp={onHelp}
      onSave={save}
      onAutoDetectBrackets={autoDetectBrackets}
    />
  );
}
