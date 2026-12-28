import React from "react";
import { appInvoke } from "../../app/runtime";
import { useTr } from "../../i18n";
import { PROJECT_FILTER } from "../../lib/paths";
import { pathBaseName as baseName } from "../../lib/paths";
import {
  DEFAULT_CONTENT_GAP_MULTIPLE,
  DEFAULT_FIXED_COUNT,
  DEFAULT_MIN_IMAGES,
  DEFAULT_PATTERN,
  DETECTION_MODES,
  EMPTY_TEMPLATE_PATH,
  isEmptyTemplatePath,
  moveGroup,
  moveImage,
  groupFromManualSelection,
  loadRecentTemplates,
  persistRecentTemplates,
  removeGroup,
  removeImage,
  renameGroup,
  sortPaths,
  type DetectGroupsResponse,
  type DetectionMode,
  type GenerateResponse,
  type WizardGroup,
} from "./batchBuilderWizardModel";

const RECENT_TEMPLATES_KEY = "as_batch_builder_recent_templates_v1";

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * the Batch Builder wizard window body (a 2-step
 * `21_batch_builder` layout). Step 1 detects panoramas in a folder through
 * the existing fixed-count grouping (`batch_builder_detect_groups`) or takes
 * a manual image selection, into an editable groups table. Step 2 generates
 * one project per group from a template and writes the batch list
 * (`batch_builder_generate_projects`).
 */
export const BatchBuilderWizard = React.memo(function BatchBuilderWizard(props: {
  /** Fired after a successful generate when "send to Batch Stitcher" is on. */
  onOpenBatchStitcher?: () => void;
}) {
  const tr = useTr();
  const [sourceFolder, setSourceFolder] = React.useState("");
  const [pattern, setPattern] = React.useState(DEFAULT_PATTERN);
  const [recursive, setRecursive] = React.useState(true);
  const [detectionMode, setDetectionMode] = React.useState<DetectionMode>("fixed_count");
  const [fixedCount, setFixedCount] = React.useState(DEFAULT_FIXED_COUNT);
  const [minImages, setMinImages] = React.useState(DEFAULT_MIN_IMAGES);
  const [contentGapMultiple, setContentGapMultiple] = React.useState(DEFAULT_CONTENT_GAP_MULTIPLE);
  const [groups, setGroups] = React.useState<WizardGroup[]>([]);
  const [unassigned, setUnassigned] = React.useState<DetectGroupsResponse["unassigned"]>([]);
  const [templatePath, setTemplatePath] = React.useState("");
  const [recentTemplates, setRecentTemplates] = React.useState<string[]>([]);
  const [runAlignBefore, setRunAlignBefore] = React.useState(true);
  const [batchListPath, setBatchListPath] = React.useState("");
  const [deleteProjectAfter, setDeleteProjectAfter] = React.useState(false);
  const [sendToBatchStitcher, setSendToBatchStitcher] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);
  const [status, setStatus] = React.useState<string | null>(null);
  const [busy, setBusy] = React.useState(false);

  React.useEffect(() => {
    setRecentTemplates(loadRecentTemplates(localStorage.getItem(RECENT_TEMPLATES_KEY)));
  }, []);

  const hasGroups = groups.length > 0;
  const canGenerate =
    hasGroups && templatePath.trim().length > 0 && batchListPath.trim().length > 0;

  /** Resolves with the picked folder (null = dialog cancelled). */
  async function pickSourceFolder(): Promise<string | null> {
    setError(null);
    try {
      const picked = await appInvoke<string | null>("dialog_open_folder", {
        title: tr("Choose source folder"),
        default_path: sourceFolder || null,
      });
      if (picked) setSourceFolder(picked);
      return picked;
    } catch (err) {
      setError(errorMessage(err));
      return null;
    }
  }

  /** `folderOverride` threads the just-picked folder past the stale closure. */
  async function detectPanoramas(folderOverride?: string | null) {
    const folder = folderOverride ?? sourceFolder;
    setError(null);
    setStatus(null);
    if (!folder.trim()) {
      setError(tr("Choose a source folder first"));
      return;
    }
    setBusy(true);
    try {
      const res = await appInvoke<DetectGroupsResponse>("batch_builder_detect_groups", {
        input_dir: folder,
        pattern: pattern.trim() || DEFAULT_PATTERN,
        recursive,
        fixed_count: fixedCount,
        min_images: minImages,
        mode: detectionMode,
        content_gap_multiple: contentGapMultiple,
      });
      setGroups(res.groups);
      setUnassigned(res.unassigned);
      setStatus(
        tr("Detected {count} panoramas in {folder}", {
          count: res.groups.length,
          folder: res.input_dir,
        }),
      );
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  }

  async function selectImagesManually() {
    setError(null);
    setStatus(null);
    try {
      const picked = await appInvoke<string[]>("dialog_open_files", {
        title: tr("Select images"),
        multiple: true,
        filters: [{ name: "Images", extensions: ["jpg", "jpeg", "tif", "tiff", "png"] }],
      });
      const paths = sortPaths(picked ?? []);
      if (paths.length === 0) return;
      setGroups((current) => groupFromManualSelection(paths, current).groups);
      setUnassigned([]);
      setStatus(tr("Added {count} images as a new group", { count: paths.length }));
    } catch (err) {
      setError(errorMessage(err));
    }
  }

  async function browseTemplate() {
    setError(null);
    try {
      const picked = await appInvoke<string[]>("dialog_open_files", {
        title: tr("Choose template project"),
        multiple: false,
        filters: [{ ...PROJECT_FILTER, name: "Panobella project/template" }],
      });
      const path = (picked ?? [])[0];
      if (!path) return;
      setTemplatePath(path);
      const next = persistRecentTemplates([path, ...recentTemplates]);
      setRecentTemplates(next);
      try {
        localStorage.setItem(RECENT_TEMPLATES_KEY, JSON.stringify(next));
      } catch {
        // ignore (private mode)
      }
    } catch (err) {
      setError(errorMessage(err));
    }
  }

  async function browseBatchListPath() {
    setError(null);
    try {
      const picked = await appInvoke<string | null>("dialog_save_file", {
        title: tr("Save batch list"),
        default_path: batchListPath || null,
        filters: [{ name: "Batch list", extensions: ["json"] }],
      });
      if (picked) setBatchListPath(picked);
    } catch (err) {
      setError(errorMessage(err));
    }
  }

  async function generateProjects() {
    setError(null);
    setStatus(null);
    if (!groups.length) {
      setError(tr("Detect panoramas or select images first"));
      return;
    }
    if (!templatePath.trim()) {
      setError(tr("Choose a template project first"));
      return;
    }
    if (!batchListPath.trim()) {
      setError(tr("Choose where to save the batch list first"));
      return;
    }
    setBusy(true);
    try {
      // Output projects live next to the batch list (one
      // folder per generated panorama project).
      const outDir = await appInvoke<string | null>("dialog_open_folder", {
        title: tr("Choose output folder for generated projects"),
        default_path: null,
      });
      if (!outDir) return;
      const emptyTemplate = isEmptyTemplatePath(templatePath);
      const res = await appInvoke<GenerateResponse>("batch_builder_generate_projects", {
        groups,
        template_path: emptyTemplate ? "" : templatePath,
        out_dir: outDir,
        state_path: batchListPath,
        options: {
          run_align_before: runAlignBefore,
          delete_project_after: deleteProjectAfter,
          use_empty_template: emptyTemplate,
        },
      });
      setStatus(
        tr("Generated {count} projects. Batch list: {path}", {
          count: res.jobs.length,
          path: res.state_path,
        }),
      );
      if (sendToBatchStitcher) props.onOpenBatchStitcher?.();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div
      className="flex h-full min-h-0 flex-col overflow-auto p-3 text-sm"
      data-testid="batch-builder-wizard"
    >
      <h2 className="text-base font-semibold">{tr("Batch Builder")}</h2>
      {error ? <pre className="pt-prose-error whitespace-pre-wrap">{error}</pre> : null}
      {status ? <div className="as-status-note as-status-success mt-2">{status}</div> : null}

      {/* Step 1 — detect panoramas or pick images manually. */}
      <div className="mt-3 flex items-center gap-2">
        <span className="pt-assistant-step-badge" aria-hidden="true">
          1
        </span>
        <button
          type="button"
          className="btn btn-sm"
          onClick={() => void pickSourceFolder().then((folder) => void detectPanoramas(folder))}
          disabled={busy}
          aria-label="Detect panoramas"
          title={sourceFolder || undefined}
        >
          {sourceFolder
            ? tr("Detect panoramas in {folder}…", { folder: sourceFolder })
            : tr("Detect panoramas…")}
        </button>
        <span className="text-base-content/60">{tr("or")}</span>
        <button
          type="button"
          className="btn btn-sm"
          onClick={() => void selectImagesManually()}
          disabled={busy}
          aria-label="Select images manually"
        >
          {tr("Select images manually…")}
        </button>
      </div>
      <div className="mt-2 flex flex-wrap items-center gap-3 text-xs">
        <label>
          {tr("Detection mode")}{" "}
          <select
            value={detectionMode}
            onChange={(e) => setDetectionMode(e.target.value as DetectionMode)}
            aria-label="Detection mode"
            className="select select-xs"
          >
            {DETECTION_MODES.map((mode) => (
              <option key={mode} value={mode}>
                {mode === "fixed_count" ? tr("Fixed count") : tr("By content (EXIF time)")}
              </option>
            ))}
          </select>
        </label>
        {detectionMode === "fixed_count" ? (
          <label>
            {tr("Images per panorama")}{" "}
            <input
              type="number"
              min={1}
              value={fixedCount}
              onChange={(e) => setFixedCount(Math.max(1, Number(e.target.value) || 1))}
              aria-label="Images per panorama (fixed count)"
              className="input input-xs w-16"
            />
          </label>
        ) : (
          <label
            title={tr(
              "Split when the time gap between shots exceeds this multiple of the median interval",
            )}
          >
            {tr("Split gap (× median interval)")}{" "}
            <input
              type="number"
              min={1}
              value={contentGapMultiple}
              onChange={(e) => setContentGapMultiple(Math.max(1, Number(e.target.value) || 1))}
              aria-label="Split gap multiple of the median interval"
              className="input input-xs w-16"
            />
          </label>
        )}
        <label>
          {tr("Minimum images")}{" "}
          <input
            type="number"
            min={1}
            value={minImages}
            onChange={(e) => setMinImages(Math.max(1, Number(e.target.value) || 1))}
            aria-label="Minimum images per panorama"
            className="input input-xs w-16"
          />
        </label>
        <label>
          {tr("Pattern")}{" "}
          <input
            type="text"
            value={pattern}
            onChange={(e) => setPattern(e.target.value)}
            aria-label="File pattern"
            className="input input-xs w-24"
          />
        </label>
        <label className="flex items-center gap-1">
          <input
            type="checkbox"
            checked={recursive}
            onChange={(e) => setRecursive(e.target.checked)}
            aria-label="Include subfolders"
          />
          {tr("Include subfolders")}
        </label>
      </div>

      {/* Editable groups table (group → ordered image list). */}
      <div
        className="border-base-300/40 mt-3 min-h-0 flex-1 overflow-auto border"
        data-testid="wizard-groups-table"
      >
        {hasGroups ? (
          <table className="w-full border-collapse">
            <tbody>
              {groups.map((group, gi) => (
                <React.Fragment key={`${group.name}:${gi}`}>
                  <tr className="bg-base-200/40">
                    <td className="px-2 py-1">
                      <input
                        type="text"
                        value={group.name}
                        onChange={(e) => setGroups((cur) => renameGroup(cur, gi, e.target.value))}
                        aria-label={`Group ${gi + 1} name`}
                        className="input input-xs w-48"
                      />
                    </td>
                    <td className="text-base-content/60 px-2 py-1 text-xs">
                      {tr("{count} images", { count: group.images.length })}
                    </td>
                    <td className="px-2 py-1 text-right">
                      <button
                        type="button"
                        aria-label={`Move group ${gi + 1} up`}
                        disabled={gi === 0}
                        onClick={() => setGroups((cur) => moveGroup(cur, gi, gi - 1))}
                      >
                        ↑
                      </button>
                      <button
                        type="button"
                        aria-label={`Move group ${gi + 1} down`}
                        disabled={gi === groups.length - 1}
                        onClick={() => setGroups((cur) => moveGroup(cur, gi, gi + 1))}
                      >
                        ↓
                      </button>
                      <button
                        type="button"
                        aria-label={`Remove group ${gi + 1}`}
                        onClick={() => setGroups((cur) => removeGroup(cur, gi))}
                      >
                        ✕
                      </button>
                    </td>
                  </tr>
                  {group.images.map((image, ii) => (
                    <tr key={`${image}:${ii}`}>
                      <td className="px-2 py-0.5 pl-6 font-mono text-xs" title={image}>
                        {baseName(image)}
                      </td>
                      <td className="text-base-content/40 px-2 py-0.5 text-xs" title={image}>
                        {image}
                      </td>
                      <td className="px-2 py-0.5 text-right text-xs">
                        <button
                          type="button"
                          aria-label={`Move image ${baseName(image)} up in group ${gi + 1}`}
                          disabled={ii === 0}
                          onClick={() => setGroups((cur) => moveImage(cur, gi, ii, ii - 1))}
                        >
                          ↑
                        </button>
                        <button
                          type="button"
                          aria-label={`Move image ${baseName(image)} down in group ${gi + 1}`}
                          disabled={ii === group.images.length - 1}
                          onClick={() => setGroups((cur) => moveImage(cur, gi, ii, ii + 1))}
                        >
                          ↓
                        </button>
                        <button
                          type="button"
                          aria-label={`Remove image ${baseName(image)} from group ${gi + 1}`}
                          onClick={() => setGroups((cur) => removeImage(cur, gi, ii))}
                        >
                          ✕
                        </button>
                      </td>
                    </tr>
                  ))}
                </React.Fragment>
              ))}
            </tbody>
          </table>
        ) : (
          <div className="text-base-content/50 p-6 text-center">
            {tr("No panoramas yet — detect them in a folder or select images manually.")}
          </div>
        )}
      </div>
      {unassigned.length > 0 ? (
        <div className="text-warning mt-1 text-xs">
          {tr("{count} images were left out (remainder below the minimum): {paths}", {
            count: unassigned.length,
            paths: unassigned.map((u) => u.path).join(", "),
          })}
        </div>
      ) : null}

      {/* Step 2 — generate projects into a batch list. */}
      <div className="border-base-300/40 mt-3 border-t pt-3">
        <div className="flex items-center gap-2">
          <span className="pt-assistant-step-badge" aria-hidden="true">
            2
          </span>
          <span className="font-semibold">{tr("Generate projects:")}</span>
        </div>
        <div className="mt-2 grid gap-2">
          <div className="flex items-center gap-2">
            <label className="w-40 shrink-0" htmlFor="wizard-template-select">
              {tr("Use template:")}
            </label>
            <select
              id="wizard-template-select"
              className="select select-sm w-72"
              value={templatePath}
              onChange={(e) => setTemplatePath(e.target.value)}
              aria-label="Use template"
            >
              <option value="">{tr("Choose a template…")}</option>
              <option value={EMPTY_TEMPLATE_PATH}>{tr("Empty template")}</option>
              {recentTemplates.map((path) => (
                <option key={path} value={path}>
                  {path}
                </option>
              ))}
              {templatePath && !recentTemplates.includes(templatePath) ? (
                <option value={templatePath}>{templatePath}</option>
              ) : null}
            </select>
            <button type="button" className="btn btn-sm" onClick={() => void browseTemplate()}>
              {tr("Browse…")}
            </button>
          </div>
          <div className="flex items-start gap-2">
            <span className="w-40 shrink-0">{tr("The Batch Stitcher:")}</span>
            <div className="grid gap-1">
              <label className="flex items-center gap-2">
                <input
                  type="radio"
                  name="wizard-align-mode"
                  checked={runAlignBefore}
                  onChange={() => setRunAlignBefore(true)}
                  aria-label="Run Align Images for each project before stitching"
                />
                {tr("will run 'Align Images' for each individual project before stitching")}
              </label>
              <label className="flex items-center gap-2">
                <input
                  type="radio"
                  name="wizard-align-mode"
                  checked={!runAlignBefore}
                  onChange={() => setRunAlignBefore(false)}
                  aria-label="Will not run Align Images; stitch exactly like the template"
                />
                {tr(
                  "will not run 'Align Images': each panorama will be stitched exactly like the template",
                )}
              </label>
            </div>
          </div>
          <div className="flex items-center gap-2">
            <label className="w-40 shrink-0" htmlFor="wizard-batch-list-path">
              {tr("Save to Batch List:")}
            </label>
            <input
              id="wizard-batch-list-path"
              type="text"
              className="input input-sm flex-1"
              value={batchListPath}
              onChange={(e) => setBatchListPath(e.target.value)}
              aria-label="Batch list save path"
            />
            <button type="button" className="btn btn-sm" onClick={() => void browseBatchListPath()}>
              {tr("Browse…")}
            </button>
          </div>
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              checked={deleteProjectAfter}
              onChange={(e) => setDeleteProjectAfter(e.target.checked)}
              aria-label="Delete project files after batch processing"
            />
            {tr("Delete project files after batch processing")}
          </label>
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              checked={sendToBatchStitcher}
              onChange={(e) => setSendToBatchStitcher(e.target.checked)}
              aria-label="Send the generated Batch List to the Batch Stitcher"
            />
            {tr("Send the generated Batch List to the Batch Stitcher")}
          </label>
        </div>
        <div className="mt-3">
          <button
            type="button"
            className="btn btn-sm btn-primary"
            onClick={() => void generateProjects()}
            disabled={busy || !canGenerate}
            aria-label="Generate projects"
          >
            {tr("Generate projects")}
          </button>
        </div>
      </div>
    </div>
  );
});
