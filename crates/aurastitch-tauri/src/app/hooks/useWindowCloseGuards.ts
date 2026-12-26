import React from "react";
import type { DialogApi } from "../../components/dialogs/useDialogs";
import { appGetCurrentWindow, appInvoke, appListen, appIsMacLikePlatform } from "../../runtime";
import type { ProjectStateResponse } from "../types";

type CloseGuardDialogs = Pick<DialogApi, "confirm">;
type CloseRequestEvent = { preventDefault?: () => void };
type CloseGuardWindow = {
  onCloseRequested?: (
    handler: (event: CloseRequestEvent) => void | Promise<void>,
  ) => Promise<() => void>;
  destroy?: () => void | Promise<void>;
};

type UseWindowCloseGuardsArgs = {
  tr: (key: string, vars?: Record<string, string>) => string;
  dialogs: CloseGuardDialogs;
  stateRef: React.MutableRefObject<ProjectStateResponse | null>;
};

export function useWindowCloseGuards({ tr, dialogs, stateRef }: UseWindowCloseGuardsArgs) {
  const confirm = dialogs.confirm;
  React.useEffect(() => {
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      if (!stateRef.current?.dirty) {
        return;
      }
      event.preventDefault();
      event.returnValue = "";
    };

    window.addEventListener("beforeunload", onBeforeUnload);
    return () => window.removeEventListener("beforeunload", onBeforeUnload);
  }, [stateRef]);

  React.useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    let unlistenQuit: (() => void) | undefined;
    let confirming = false;
    const currentWindow = appGetCurrentWindow() as CloseGuardWindow;

    async function confirmLoss(quit: boolean): Promise<boolean> {
      const current = stateRef.current;
      if (!current?.dirty) return true;
      const label = current.project_path ?? tr("Untitled project");
      return confirm({
        title: tr("Unsaved changes"),
        message: tr("Close {label}? Unsaved changes will be lost.", { label }),
        danger: true,
        confirmText: quit ? tr("Quit") : tr("Close"),
        cancelText: tr("Cancel"),
        defaultAction: "cancel",
      });
    }

    // Register the close guard FIRST in the effect body: the promise starts
    // at call time (no awaits precede it), so this is the earliest the JS
    // side can attach. A residual window remains regardless — Tauri's
    // `onCloseRequested` only guards closes after its internal
    // registration round trip completes, so a close landing in the first
    // milliseconds still skips this handler. The synchronous belt for that
    // window is the `beforeunload` listener in the effect above (it checks
    // the dirty state via stateRef with no IPC at all), and the backend
    // quit guard (`aurastitch://quit-requested`, registered below) covers
    // the app-quit path independently.
    if (typeof currentWindow.onCloseRequested === "function") {
      // Invoke on its Window receiver: Tauri's method calls this.listen.
      void currentWindow
        .onCloseRequested(async (event) => {
          if (appIsMacLikePlatform()) {
            // Rust hides the main window on macOS; the session stays alive.
            // Prevent Tauri's JS wrapper from destroying it after this callback.
            event.preventDefault?.();
            return;
          }
          if (!stateRef.current?.dirty) return;
          event.preventDefault?.();
          if (disposed || confirming) return;
          confirming = true;
          try {
            if ((await confirmLoss(false)) && !disposed) await currentWindow.destroy?.();
          } finally {
            confirming = false;
          }
        })
        .then((stop) => {
          if (disposed) stop();
          else unlisten = stop;
        })
        .catch(() => {});
    }

    void appListen("aurastitch://quit-requested", () => {
      if (disposed || confirming) return;
      confirming = true;
      void (async () => {
        try {
          if ((await confirmLoss(true)) && !disposed) await appInvoke("app_quit_confirmed");
        } finally {
          confirming = false;
        }
      })().catch((error: unknown) => {
        if (!disposed)
          void confirm({
            title: tr("Error"),
            message: String(error),
            confirmText: tr("OK"),
            cancelText: tr("OK"),
            defaultAction: "cancel",
          });
      });
    })
      .then((stop) => {
        if (disposed) stop();
        else unlistenQuit = stop;
      })
      .catch(() => {});

    return () => {
      disposed = true;
      unlisten?.();
      unlistenQuit?.();
    };
  }, [confirm, stateRef, tr]);
}
