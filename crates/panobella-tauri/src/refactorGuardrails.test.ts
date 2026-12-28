import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vite-plus/test";

const SRC_ROOT = path.resolve(import.meta.dirname);

function read(relativePath: string) {
  return fs.readFileSync(path.join(SRC_ROOT, relativePath), "utf8");
}

function walk(relativePath: string): string[] {
  const root = path.join(SRC_ROOT, relativePath);
  const entries = fs.readdirSync(root, { withFileTypes: true });
  const files: string[] = [];
  for (const entry of entries) {
    const nextRelative = path.join(relativePath, entry.name);
    if (entry.isDirectory()) {
      files.push(...walk(nextRelative));
      continue;
    }
    if (!entry.name.endsWith(".ts") && !entry.name.endsWith(".tsx")) continue;
    if (entry.name.endsWith(".test.ts") || entry.name.endsWith(".test.tsx")) continue;
    files.push(nextRelative);
  }
  return files;
}

function lineCount(relativePath: string) {
  return read(relativePath).split("\n").length;
}

describe("React refactor guardrails", () => {
  it("does not use legacy DaisyUI v4 theme tokens in styles.css", () => {
    const styles = read("styles.css");
    expect(styles).not.toMatch(/hsl\(var\(--(?:b1|b2|b3|bc|p|er)\b/);
  });

  it("does not mutate DOM styles directly in the React UI layer", () => {
    const uiFiles = walk(".");

    // Narrow exception: the virtualized source-images table computes spacer
    // row heights in pixels at runtime; inline `style` is the only way to
    // express arbitrary computed values without direct DOM mutation.
    const STYLE_PROP_ALLOWLIST = new Set([
      // PtWindow drag/resize geometry and the persisted CP-table dock
      // height are arbitrary pixel values computed at runtime; inline `style`
      // is the only way to express them (same rationale as the table spacer).
      path.join("workbench", "widgets", "PtWindow.tsx"),
      path.join("workbench", "shell", "CpTableRow.tsx"),
      // The crop rect overlay scales runtime output-space pixel
      // coords into the rendered preview, and the zoom/EV stage carries
      // computed widths and the view-only brightness filter.
      path.join("workbench", "panels", "CropPanel.tsx"),
      // The table context menu positions at the pointer (viewport
      // pixel coordinates that only exist at event time).
      path.join("workbench", "panels", "SourceImagesPanel.tsx"),
      // The PE canvas compat path carries the view-local transform
      // (pan/zoom/roll) and the settle-frame opacity — renderer state that
      // only exists at frame time (same rationale as the PtWindow geometry).
      path.join("workbench", "panoramaEditor", "PeCanvas.tsx"),
      // The CP editor positions chips at control-point coordinates
      // (% of the image), sizes the zoom stage from the zoom factor, and
      // drives the magnifier loupe's background geometry (magnification ×
      // cursor position) — values that only exist at view time.
      path.join("workbench", "panels", "ControlPointsPanel.tsx"),
      // The modal job-progress bar's fill width is a runtime
      // percentage from the job's progress value (same rationale as the
      // PtWindow geometry).
      path.join("workbench", "dialogs", "JobProgressDialog.tsx"),
    ]);

    for (const file of uiFiles) {
      const source = read(file);
      expect(source).not.toMatch(/\b(?:node|el)\.style\./);
      // `walk` yields paths already relative to SRC_ROOT.
      if (STYLE_PROP_ALLOWLIST.has(path.normalize(file))) continue;
      expect(source).not.toMatch(/\bstyle=/);
    }
  });

  it("keeps rehosted tab modules on shared types instead of local any aliases", () => {
    // The any-alias rule covers the workbench tree.
    const rehostedDirs = [
      path.join(SRC_ROOT, "workbench", "panels", "lensSettings"),
      path.join(SRC_ROOT, "workbench", "panels", "sourceImages"),
      path.join(SRC_ROOT, "workbench", "panels", "exposure"),
      path.join(SRC_ROOT, "workbench", "panoramaEditor", "annotations"),
      path.join(SRC_ROOT, "workbench", "panoramaEditor", "masking"),
      path.join(SRC_ROOT, "workbench", "panoramaEditor", "inspection"),
    ];
    for (const dir of rehostedDirs) {
      for (const name of fs.readdirSync(dir).filter((name) => name.endsWith(".tsx"))) {
        const source = fs.readFileSync(path.join(dir, name), "utf8");
        expect(source, name).not.toMatch(/type\s+\w+\s*=\s*any;/);
      }
    }
  });

  it("keeps shared path filename helpers centralized", () => {
    const rehostedFiles = [
      ...walk(path.join("workbench", "panels", "lensSettings")),
      ...walk(path.join("workbench", "panels", "sourceImages")),
      ...walk(path.join("workbench", "panels", "exposure")),
      ...walk(path.join("workbench", "panoramaEditor", "annotations")),
      ...walk(path.join("workbench", "panoramaEditor", "masking")),
    ];
    for (const file of rehostedFiles) {
      const source = read(file);
      expect(source).not.toMatch(/function\s+fileName\s*\(/);
    }
  });

  it("centralizes dialog rendering through the shared provider/outlet", () => {
    expect(read("App.tsx")).toContain("DialogsProvider");
    expect(read(path.join("app", "AppShell.tsx"))).toContain("<DialogsOutlet");

    const uiFiles = walk(".");

    for (const file of uiFiles) {
      const source = read(file);
      expect(source).not.toContain("dialogs.outlet");
    }
  });

  it("keeps reviewed refactor boundaries on shared types instead of any", () => {
    const reviewedFiles = [
      "uiMode.ts",
      path.join("workbench", "panels", "exposure", "PhotometricTab.tsx"),
      path.join("workbench", "panels", "exposure", "PhotometricTabContainer.tsx"),
      path.join("app", "hooks", "useAppCommandActions.ts"),
      path.join("app", "hooks", "useAppCommandSystem.ts"),
      path.join("components", "integrations", "PluginsAdaptersPanel.tsx"),
      path.join("components", "integrations", "HooksSettingsPanel.tsx"),
      path.join("components", "integrations", "ExternalToolsPanel.tsx"),
      path.join("components", "diagnostics", "DiagnosticsCenter.tsx"),
      path.join("components", "JobCenter.tsx"),
      path.join("components", "dialogs", "PromptDialog.tsx"),
      path.join("components", "dialogs", "ConfirmDialog.tsx"),
      path.join("shortcuts", "keymap.ts"),
      path.join("viewer", "support.ts"),
      path.join("i18n", "index.tsx"),
      path.join("help", "markdown.tsx"),
    ];

    for (const file of reviewedFiles) {
      const source = read(file);
      expect(source).not.toMatch(/\bany\b/);
    }
  });

  it("keeps top-level shell and rehosted panels below guardrail size ceilings", () => {
    expect(lineCount("App.tsx")).toBeLessThanOrEqual(40);
    expect(lineCount(path.join("app", "AppShell.tsx"))).toBeLessThanOrEqual(540);
    expect(
      lineCount(path.join("workbench", "panels", "sourceImages", "RigStereoPanel.tsx")),
    ).toBeLessThanOrEqual(400);
    expect(
      lineCount(
        path.join("workbench", "panels", "sourceImages", "rig-stereo", "RigDraftEditor.tsx"),
      ),
    ).toBeLessThanOrEqual(320);
    expect(
      lineCount(
        path.join("workbench", "panels", "sourceImages", "rig-stereo", "StereoWorkflowSection.tsx"),
      ),
    ).toBeLessThanOrEqual(260);
  });

  it("keeps batch and photometric modules decomposed into focused files", () => {
    // BatchCenter + batch-center/* retired with their surface; the
    // Batch Stitcher surface is the queue home.
    expect(lineCount(path.join("components", "batch", "BatchBuilder.tsx"))).toBeLessThanOrEqual(
      320,
    );
    expect(
      lineCount(path.join("components", "batch", "batch-builder", "BatchBuilderConfigPanel.tsx")),
    ).toBeLessThanOrEqual(280);
    expect(
      lineCount(
        path.join("components", "batch", "batch-builder", "BatchBuilderPreviewSidebar.tsx"),
      ),
    ).toBeLessThanOrEqual(100);
    expect(
      lineCount(
        path.join("components", "batch", "batch-builder", "BatchBuilderGroupDetailPanel.tsx"),
      ),
    ).toBeLessThanOrEqual(130);
    expect(
      lineCount(
        path.join("components", "batch", "batch-builder", "BatchBuilderUnassignedPanel.tsx"),
      ),
    ).toBeLessThanOrEqual(130);
    expect(
      lineCount(path.join("workbench", "panels", "exposure", "PhotometricTab.tsx")),
    ).toBeLessThanOrEqual(180);
    // Raised once when the formatter reflowed the file; split it before raising again.
    expect(
      lineCount(path.join("workbench", "panels", "exposure", "photometric", "sections.tsx")),
    ).toBeLessThanOrEqual(600);
  });

  it("keeps extracted preference, lens, masking, and editor modules focused", () => {
    expect(
      lineCount(path.join("app", "preferences-panel", "MonitorColorPreferencesSection.tsx")),
    ).toBeLessThanOrEqual(180);
    expect(
      lineCount(path.join("workbench", "panels", "lensSettings", "useLensProfilesActions.ts")),
    ).toBeLessThanOrEqual(80);
    expect(
      lineCount(
        path.join("workbench", "panels", "lensSettings", "useLensProfileLibraryActions.ts"),
      ),
    ).toBeLessThanOrEqual(280);
    expect(
      lineCount(
        path.join("workbench", "panels", "lensSettings", "useLensProfileBindingActions.ts"),
      ),
    ).toBeLessThanOrEqual(240);
    expect(
      lineCount(
        path.join("workbench", "panels", "lensSettings", "useLensProfileCalibrationActions.ts"),
      ),
    ).toBeLessThanOrEqual(120);
    // Raised once when the formatter reflowed the file; split it before raising again.
    expect(
      lineCount(path.join("workbench", "panoramaEditor", "masking", "MaskCanvas.tsx")),
    ).toBeLessThanOrEqual(360);
    expect(
      lineCount(path.join("workbench", "panoramaEditor", "masking", "MaskingControls.tsx")),
    ).toBeLessThanOrEqual(240);
    expect(
      lineCount(path.join("workbench", "panoramaEditor", "inspection", "ParallaxPanel.tsx")),
    ).toBeLessThanOrEqual(80);
    expect(
      lineCount(
        path.join("workbench", "panoramaEditor", "inspection", "ParallaxConfigSection.tsx"),
      ),
    ).toBeLessThanOrEqual(180);
    expect(
      lineCount(
        path.join("workbench", "panoramaEditor", "inspection", "ParallaxPlanesSection.tsx"),
      ),
    ).toBeLessThanOrEqual(220);
  });

  it("keeps React test suites split into focused files", () => {
    const testFiles = walk(".").filter((file) => file.endsWith(".test.tsx"));
    for (const file of testFiles) {
      expect(lineCount(file)).toBeLessThanOrEqual(650);
    }
  });
});
