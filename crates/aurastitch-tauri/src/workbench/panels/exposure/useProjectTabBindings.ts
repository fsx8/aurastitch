import React from "react";
import { useShallow } from "zustand/react/shallow";
import type { HelpId } from "../../../help/registry";
import { useAppStore } from "../../../app/store";

export function useProjectTabBindings(helpId: HelpId) {
  const { state, applyProjectState, setError, setHelpId, setHelpOpen } = useAppStore(
    useShallow((store) => ({
      state: store.projectState,
      applyProjectState: store.applyProjectState,
      setError: store.setError,
      setHelpId: store.setHelpId,
      setHelpOpen: store.setHelpOpen,
    }))
  );

  const onHelp = React.useCallback(() => {
    setHelpId(helpId);
    setHelpOpen(true);
  }, [helpId, setHelpId, setHelpOpen]);

  return {
    state,
    applyProjectState,
    setError,
    onHelp,
  };
}
