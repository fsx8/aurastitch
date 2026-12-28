import React from "react";
import { appInvoke, appListen } from "../runtime";

type OpenProject = (path: string, options?: { keepAutosave?: boolean }) => Promise<void>;

/** Opens what Finder hands over, the way File > Open does. Waits for boot, so
 * that the restored session cannot replace the opened project. */
export function useOpenedFiles(booted: boolean, openProject: OpenProject) {
  const openRef = React.useRef(openProject);
  React.useEffect(() => {
    openRef.current = openProject;
  }, [openProject]);

  React.useEffect(() => {
    if (!booted) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const take = async (atLaunch: boolean) => {
      const path = await appInvoke<string | null>("app_take_opened_file").catch(() => null);
      if (path) await openRef.current(path, { keepAutosave: atLaunch });
    };
    void appListen("panobella://open-file", () => void take(false))
      .catch(() => undefined)
      .then((stop) => {
        if (disposed) stop?.();
        else unlisten = stop;
        void take(true);
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [booted]);
}
