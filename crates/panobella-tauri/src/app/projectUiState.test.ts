import { describe, expect, it } from "vite-plus/test";
import {
  loadProjectUiState,
  migrateProjectUiState,
  projectUiStateStorageKey,
} from "./projectUiState";

describe("projectUiState", () => {
  it("normalizes invalid saved state safely", () => {
    expect(
      migrateProjectUiState({
        export: { legacy_qtvr: "sometimes", latest_output_path: 42 },
        operations_open: "later",
      }),
    ).toEqual({
      version: 1,
      export: { legacy_qtvr: false, latest_output_path: null },
    });
  });

  it("migrates legacy export toggle fields", () => {
    expect(
      migrateProjectUiState({
        exportLegacyQtvr: true,
        export: { latest_output_path: "/tmp/out/pano.jpg" },
      }),
    ).toEqual({
      version: 1,
      export: { legacy_qtvr: true, latest_output_path: "/tmp/out/pano.jpg" },
    });
  });

  it("ignores retired tray and refine-inspector keys instead of reusing them", () => {
    const storage = {
      getItem: (key: string) =>
        key === projectUiStateStorageKey("/tmp/project.json")
          ? JSON.stringify({
              active_refine_tool: "retouch",
              compare_mode: "patches",
              expanded_inspector_sections: { retouch: true },
              operations_open: true,
            })
          : null,
    };

    expect(loadProjectUiState(storage, "/tmp/project.json")).toEqual({
      version: 1,
      export: { legacy_qtvr: false, latest_output_path: null },
    });
  });
});
