import { beforeEach, describe, expect, it } from "vite-plus/test";
import { DEFAULT_EXPORT_CHOICE, loadExportChoice, saveExportChoice } from "./exportPreference";
import { createAppStore } from "./store";

describe("export choice", () => {
  beforeEach(() => localStorage.clear());

  it("starts with JPEG", () => {
    expect(createAppStore().getState().exportFormat).toBe("jpeg");
  });

  it("keeps what was chosen, which wins over the default", () => {
    const store = createAppStore();
    store.getState().setExportFormat("tiff");
    store.getState().setExportIndividualLayers(true);
    expect(createAppStore().getState().exportFormat).toBe("tiff");
    expect(createAppStore().getState().exportIndividualLayers).toBe(true);
  });

  it("ignores what it cannot read", () => {
    localStorage.setItem("aurastitch.export-choice", "{");
    expect(loadExportChoice()).toEqual(DEFAULT_EXPORT_CHOICE);
    saveExportChoice({ exportFormat: "gif" as never });
    expect(loadExportChoice().exportFormat).toBe("jpeg");
  });
});
