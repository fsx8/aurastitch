import { screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vite-plus/test";
import { resetRecoveryPromptGateForTests } from "./app/recoveryPromptGate";
import { invokeMock, makeState, renderApp } from "./test/appTestHarness";

/**
 * The untitled-autosave recovery prompt used a
 * `useRef` once-gate that reset on any AppShell remount — a mid-session
 * webview reload re-armed the boot effect while the stale
 * `unsaved.autosave.json` still made `untitled_autosave_available` true, and
 * the dialog re-raised over whatever the user was doing. The gate is module
 * scope now: at most one prompt per webview session.
 */

const RESTORED_PROJECT_PATH = "/tmp/aurastitch-test/boat.json";

function baseInvokeMock(projectState: unknown) {
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
      return Promise.resolve(null);
    if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
    if (cmd === "app_plan_open_paths")
      return Promise.resolve({
        image_paths: [],
        project_paths: [],
        viewer_paths: [],
        batch_lists: [],
        unsupported_paths: [],
        errors: [],
      });
    if (cmd === "project_get") return Promise.resolve(projectState);
    if (cmd === "recipes_list_builtin") return Promise.resolve([]);
    if (cmd === "project_list_recovery_points") return Promise.resolve([]);
    if (cmd === "jobs_list") return Promise.resolve([]);
    if (cmd === "settings_get_monitor_preview_status") {
      return Promise.resolve({
        current_monitor: {
          key: "Studio Display|5120x2880|0,0|2.000",
          name: "Studio Display",
          position: [0, 0],
          size: [5120, 2880],
          scale_factor: 2,
        },
        available_monitors: [],
        mode: "automatic",
        resolved_source: "automatic_fallback",
        resolved_profile_path: null,
        resolved_profile_description: null,
        applied: false,
        warnings: [],
      });
    }
    return Promise.reject(new Error(`unexpected command ${cmd}`));
  });
}

/** Boot applied the project state once the document title shows the project. */
async function waitForBootApplied(): Promise<void> {
  await waitFor(() => expect(document.title).toBe("boat.json — AuraStitch"));
  // Give any (buggy) late prompt one macrotask to render before asserting
  // its absence.
  await new Promise((resolve) => setTimeout(resolve, 25));
}

describe("App untitled-autosave recovery prompt", () => {
  beforeEach(() => {
    resetRecoveryPromptGateForTests();
    document.title = "";
  });

  it("raises the recovery prompt once per webview session — a remount must not re-raise", async () => {
    baseInvokeMock({
      ...makeState([]),
      project_path: RESTORED_PROJECT_PATH,
      untitled_autosave_available: true,
    });

    const first = renderApp();
    expect(await screen.findByTestId("recovery-untitled-note")).toBeInTheDocument();
    first.unmount();

    // Mid-session remount (the observed webview reload under full-CPU debug
    // renders): the boot marker is still set, but the prompt must not come
    // back within the same webview session.
    renderApp();
    await waitForBootApplied();
    expect(screen.queryByTestId("recovery-untitled-note")).not.toBeInTheDocument();
  });

  it("does not raise the prompt without the untitled-autosave marker", async () => {
    // Saved project open (the marker only matters then), but no stale
    // untitled autosave behind it.
    baseInvokeMock({ ...makeState([]), project_path: RESTORED_PROJECT_PATH });
    renderApp();
    await waitForBootApplied();
    expect(screen.queryByTestId("recovery-untitled-note")).not.toBeInTheDocument();
  });
});
