import React from "react";
import { k, useTr } from "../../i18n";
import { useAppStore } from "../../app/store";
import { appInvoke } from "../../runtime";
import { pickSaveFile } from "../../tauriDialogs";
import type { PreferencesV1, ProjectStateResponse } from "../../app/types";
import { PtButton } from "../widgets/PtButton";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtDropdown } from "../widgets/PtDropdown";
import { PtNumberField } from "../widgets/PtNumberField";
import { PtWindow, type PtWindowProps } from "../widgets/PtWindow";
import { fileNameOf } from "./PtPreviewThumb";

/**
 * Create Panorama panel.
 *
 * Format honesty: the
 * dropdown ships only entries that really work. `job_start_create` honors the
 * main-output format (PNG / JPEG / TIFF, routed through the engine's format
 * writers; the extension is normalized) plus optional legacy QTVR sidecars
 * (`.equirect.jpg` + `.qtvr.mov`, spherical 2:1 only). PSD/PSB write one
 * transparent layer plus the composite; per-image layers come from the
 * separate "Individual layers" toggle.
 *
 * W×H + Scale % write the framing state through `editor_set_output_size`
 * — exactly the Preview-panel path, no render-path framing (ADR-0004). The
 * "optimum size" reference is the output size as framed by align; the Scale
 * field multiplies it (100 = optimum).
 *
 * 8-bit dithering ("dither"): the Advanced dropdown picks
 * default|none|ordered|floyd-steinberg. "default" (the store default) omits
 * the field from format_options so `project.output.dither` governs; explicit
 * choices ride `job_start_create`'s validated format_options intake.
 */

export type CreateFormat = "png" | "png16" | "jpeg" | "tiff" | "exr" | "jxl" | "jxl16" | "jp2" | "psd" | "psb";

type FormatEntry = {
  value: CreateFormat | "qtvr_legacy";
  label: string;
};

export const AUDITED_FORMAT_ENTRIES: FormatEntry[] = [
  // k() marks the labels for the english-locale extraction sync test: they
  // render through tr(entry.label), which the extractor cannot see as a
  // literal key. Technical format names stay locale-neutral in es/fr.
  { value: "png", label: k("PNG (.png)") },
  { value: "png16", label: k("PNG 16-bit (.png)") },
  { value: "jpeg", label: k("JPEG (.jpg)") },
  { value: "tiff", label: k("TIFF (.tif)") },
  { value: "exr", label: k("EXR (.exr)") },
  // JPEG XL rides the optional jxl-encode feature; without it the backend
  // job fails with an actionable "rebuild with --features jxl-encode" error.
  { value: "jxl", label: k("JPEG XL (.jxl)") },
  // 16-bit JXL (Png16 naming precedent): renders through the engine's
  // native 16-bit pipeline path — no dither, no rescale.
  { value: "jxl16", label: k("JPEG XL 16-bit (.jxl)") },
  { value: "jp2", label: k("JPEG 2000 (.jp2)") },
  // PSD and PSB are separate choices: PSD fails past 30000 px per side
  // or 2 GB with a "use PSB" error.
  { value: "psd", label: k("Photoshop (.psd)") },
  { value: "psb", label: k("Photoshop large document (.psb)") },
  // The QTVR sidecars ride the main-output create (qtvr_legacy=true).
  { value: "qtvr_legacy", label: k("Legacy QTVR sidecar (.mov)") },
];

/** 8-bit output dithering ("dither"). "default" omits the
 * field from format_options so `project.output.dither` governs; the explicit
 * choices are sent per create job (backend validates off|ordered|
 * floyd-steinberg — "none" maps to off). */
export type CreateDitherChoice = "default" | "none" | "ordered" | "floyd-steinberg";

export const DITHER_OPTIONS: { value: CreateDitherChoice; label: string }[] = [
  // k() markers: these labels render through tr(option.label) (see the
  // format entries above). "Default"/"None" are ordinary catalog keys.
  { value: "default", label: k("Default") },
  { value: "none", label: k("None") },
  { value: "ordered", label: k("Ordered (Bayer 8x8)") },
  { value: "floyd-steinberg", label: k("Floyd-Steinberg") },
];
// The dither/format/colorspace labels are translated where a translation
// helps ("Default", "None") and kept locale-neutral for technical names.

/** Per-format output options ("Settings…" in the Create panel). */
export type CreateFormatOptionsState = {
  /** JPEG encoder quality 1-100. */
  jpegQuality: number;
  /** JPEG chroma subsampling (4:4:4 = full colour resolution). */
  jpegChroma: "444" | "422" | "420";
  /** TIFF sample depth. */
  tiffBitDepth: 8 | 16;
  /** TIFF compression (16-bit output; 8-bit TIFF writes uncompressed). */
  tiffCompression: "none" | "lzw" | "zip";
  /** 8-bit output dithering ("default" = omit → project.output.dither). */
  dither: CreateDitherChoice;
};

export const DEFAULT_FORMAT_OPTIONS: CreateFormatOptionsState = {
  jpegQuality: 95,
  jpegChroma: "444",
  tiffBitDepth: 8,
  tiffCompression: "zip",
  dither: "default",
};

/** Summary suffix for an explicit 8-bit dither choice ("default" = the
 * project setting governs — nothing to add). Dither is inert for 16-bit
 * TIFF / EXR float output, so only the 8-bit summaries include it. */
export function ditherSummarySuffix(dither: CreateDitherChoice): string {
  switch (dither) {
    case "none":
      return ", dither off";
    case "ordered":
      return ", ordered dither";
    case "floyd-steinberg":
      return ", Floyd-Steinberg dither";
    default:
      return "";
  }
}

function jpegChromaLabel(chroma: CreateFormatOptionsState["jpegChroma"]): string {
  return `${chroma[0]}:${chroma[1]}:${chroma[2]}`;
}

/** Summary of what the engine actually emits for the format + options. */
export function formatSettingsSummary(
  format: FormatEntry["value"],
  options: CreateFormatOptionsState
): string {
  switch (format) {
    case "qtvr_legacy":
      return "8 bits/channel, sidecars .equirect.jpg / .qtvr.mov, sRGB";
    case "jpeg":
      return `8 bits/channel, JPEG quality ${options.jpegQuality} (${jpegChromaLabel(options.jpegChroma)}), sRGB${ditherSummarySuffix(options.dither)}`;
    case "tiff":
      return options.tiffBitDepth === 16
        ? `16 bits/channel, ${options.tiffCompression === "none" ? "uncompressed" : options.tiffCompression.toUpperCase()}-compressed TIFF, sRGB`
        : `8 bits/channel, uncompressed TIFF, sRGB${ditherSummarySuffix(options.dither)}`;
    case "png16":
      return "16 bits/channel, PNG, sRGB";
    case "exr":
      return "32-bit float/channel, OpenEXR (Zip), scene-linear";
    case "jxl":
      return `8 bits/channel, JPEG XL (lossless), sRGB${ditherSummarySuffix(options.dither)}`;
    // 16-bit output is never dithered (the rgb16 render has no quantization
    // boundary), so no dither suffix — same as png16.
    case "jxl16":
      return "16 bits/channel, JPEG XL (lossless), sRGB";
    case "jp2":
      return `8 bits/channel, JPEG 2000 (lossless), sRGB${ditherSummarySuffix(options.dither)}`;
    case "psd":
      return `8 bits/channel, Photoshop PSD (RLE, transparent layer), sRGB${ditherSummarySuffix(options.dither)}`;
    case "psb":
      return `8 bits/channel, Photoshop PSB (RLE, transparent layer), sRGB${ditherSummarySuffix(options.dither)}`;
    default:
      return `8 bits/channel, PNG, sRGB${ditherSummarySuffix(options.dither)}`;
  }
}

const LDR_COLORSPACE_OPTIONS = [
  // k() markers: rendered through tr(option.label) — see the format entries.
  { value: "srgb", label: k("sRGB IEC61966-2.1") },
  { value: "display_p3", label: k("Display P3") },
  { value: "rec2020", label: k("Rec. 2020") },
  { value: "aces_cg", label: k("ACEScg (AP1, linear)") },
  { value: "aces2065_1", label: k("ACES2065-1 (AP0, linear)") },
  { value: "linear", label: k("Linear (scene-referred)") },
];

/** The Create panel's GPU note used to render the raw enum ("if_available");
 * map it to the same user-facing wording the Preferences dropdown uses.
 * k()-marked so the render site's tr() picks up the
 * translations (verified missing in es/fr during the follow-up review). */
function gpuModeLabel(mode: PreferencesV1["gpu_default"] | undefined): string {
  switch (mode) {
    case "on":
      return k("On");
    case "off":
      return k("Off");
    case "specific":
      return k("Specific device");
    case "if_available":
    case undefined:
      return k("Automatic");
  }
}

export function CreatePanoramaPanel(props: {
  commandActions: {
    job_create: (outPath?: string | null) => Promise<void>;
    save_and_send_to_batch_stitcher: () => Promise<void>;
    settings_open: () => void;
  };
}) {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const exportOutPath = useAppStore((store) => store.exportOutPath);
  const setExportOutPath = useAppStore((store) => store.setExportOutPath);
  const exportLegacyQtvr = useAppStore((store) => store.exportLegacyQtvr);
  const setExportLegacyQtvr = useAppStore((store) => store.setExportLegacyQtvr);
  const exportFormat = useAppStore((store) => store.exportFormat);
  const setExportFormat = useAppStore((store) => store.setExportFormat);
  const exportIndividualLayers = useAppStore((store) => store.exportIndividualLayers);
  const setExportIndividualLayers = useAppStore((store) => store.setExportIndividualLayers);
  const formatOptions = useAppStore((store) => store.exportFormatOptions);
  const setExportFormatOptions = useAppStore((store) => store.setExportFormatOptions);
  const latestOutput = useAppStore((store) => store.selectedJobDetail?.result_json ?? null);
  // "fix at %" of the optimum size (hooks must run before any early return).
  const [fixPercent, setFixPercent] = React.useState(100);
  // "Optimum size": the output size as currently framed (align's
  // compute_optimal_output result — ADR-0004). "%" scales it; the reference
  // is captured in state whenever the size is committed directly.
  const [optimum, setOptimum] = React.useState<{ w: number; h: number } | null>(null);
  const [optionsOpen, setOptionsOpen] = React.useState(false);

  const project = projectState?.project ?? null;
  // The output path of the most recent create job, for "View...".
  const latestOutputPath = React.useMemo(() => {
    if (!latestOutput) return null;
    try {
      const parsed = JSON.parse(latestOutput) as { output_path?: string };
      return parsed.output_path ?? null;
    } catch {
      return null;
    }
  }, [latestOutput]);

  if (!project || project.images.length === 0) {
    return <div className="pt-panel-empty">{tr("No images: add source images first.")}</div>;
  }

  const editor = project.editor;
  const crop = editor.crop_rect ?? null;
  const outW = crop ? crop.width : editor.output_width;
  const outH = crop ? crop.height : editor.output_height;
  const effectiveOptimum = optimum ?? { w: outW, h: outH };

  const format: FormatEntry["value"] = exportLegacyQtvr ? "qtvr_legacy" : exportFormat;
  const useDefaultPath = exportOutPath.trim().length === 0;
  const enabledImages = project.images.filter((image) => image.enabled);
  const canCreate = enabledImages.length >= 2;
  // The QTVR sidecar carries the legacy constraint (export/qtvr.rs): the
  // engine errors on non-2:1 spherical output, so warn up front.
  const qtvrUnsupported =
    format === "qtvr_legacy" &&
    !(project.editor.projection === "spherical" && outW === outH * 2);

  const commitSize = async (width: number, height: number) => {
    if (!Number.isFinite(width) || !Number.isFinite(height) || width < 1 || height < 1) return;
    try {
      const state = await appInvoke<ProjectStateResponse>("editor_set_output_size", {
        width: Math.round(width),
        height: Math.round(height),
        cropped: true,
      });
      applyProjectState(state);
    } catch {
      // Validation errors keep the previous size (the fields revert).
    }
  };

  const commitFixPercent = (percent: number) => {
    const clamped = Math.min(400, Math.max(1, Math.round(percent)));
    if (!optimum) setOptimum(effectiveOptimum);
    setFixPercent(clamped);
    void commitSize(
      Math.max(1, Math.round((effectiveOptimum.w * clamped) / 100)),
      Math.max(1, Math.round((effectiveOptimum.h * clamped) / 100))
    );
  };

  const browseOutput = async () => {
    setError(null);
    try {
      // Picker follows the selected main-output format; the backend
      // normalizes the extension to the canonical one anyway.
      const filterByFormat: Record<CreateFormat, { name: string; extensions: string[] }> = {
        png: { name: "PNG image", extensions: ["png"] },
        png16: { name: "PNG image (16-bit)", extensions: ["png"] },
        jpeg: { name: "JPEG image", extensions: ["jpg", "jpeg"] },
        tiff: { name: "TIFF image", extensions: ["tif", "tiff"] },
        exr: { name: "OpenEXR image", extensions: ["exr"] },
        jxl: { name: "JPEG XL image", extensions: ["jxl"] },
        jxl16: { name: "JPEG XL image (16-bit)", extensions: ["jxl"] },
        jp2: { name: "JPEG 2000 image", extensions: ["jp2"] },
        psd: { name: "Photoshop document", extensions: ["psd"] },
        psb: { name: "Photoshop large document", extensions: ["psb"] },
      };
      const picked = await pickSaveFile({
        title: tr("Output file"),
        defaultPath: `panorama.${
          exportFormat === "jpeg"
            ? "jpg"
            : exportFormat === "png16"
              ? "png"
              : exportFormat === "jxl16"
                ? "jxl"
                : exportFormat
        }`,
        filters: [filterByFormat[exportFormat]],
      });
      if (picked) setExportOutPath(picked);
    } catch (error) {
      setError(String(error));
    }
  };

  const viewOutput = async () => {
    const target = latestOutputPath ?? exportOutPath.trim();
    if (!target) return;
    setError(null);
    try {
      await appInvoke("open_path", { path: target });
    } catch (error) {
      setError(String(error));
    }
  };

  const setColorProfile = async (ldr: string) => {
    setError(null);
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_output_color_profiles", {
        ldr_profile: ldr,
        hdr_profile: null,
      });
      applyProjectState(state);
    } catch (error) {
      setError(String(error));
    }
  };

  // "Exposure planes": persists `output.blend_planes`;
  // the create job writes one full-canvas 8-bit TIFF per exposure group
  // (`<stem>_exposure_<n>.tif`) next to the panorama when enabled.
  const setBlendPlanes = async (enabled: boolean) => {
    setError(null);
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_output_blend_planes", {
        enabled,
      });
      applyProjectState(state);
    } catch (error) {
      setError(String(error));
    }
  };

  // "HDR exposure planes": persists
  // `output.hdr_blend_planes` — the same `<stem>_exposure_<n>.tif` names as
  // exposure planes but scene-linear 32-bit-float radiance (luminances match
  // the merged HDR panorama). Mutually exclusive with the
  // LDR flag (same files, one format; the backend retires the other flag).
  const setHdrBlendPlanes = async (enabled: boolean) => {
    setError(null);
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_output_hdr_blend_planes", {
        enabled,
      });
      applyProjectState(state);
    } catch (error) {
      setError(String(error));
    }
  };

  const ldrProfile = project.output?.ldr_profile ?? project.output?.colorspace ?? "srgb";
  const openAdvancedPreferences = () => {
    window.dispatchEvent(new CustomEvent("aurastitch:preferences-tab", { detail: "advanced" }));
    props.commandActions.settings_open();
  };

  return (
    <div className="pt-create" data-testid="create-panorama-panel">
      <div className="pt-create-row">
        <span className="pt-create-label">{tr("Width x height:")}</span>
        <PtNumberField
          value={outW}
          min={1}
          step={1}
          title={tr(
            "Output size in pixels. Setting it here fixes the output size and crop rectangle instead of the automatic framing."
          )}
          onCommit={(value) => {
            setOptimum({ w: value, h: outH });
            setFixPercent(100);
            void commitSize(value, outH);
          }}
        />
        <span className="pt-create-x">x</span>
        <PtNumberField
          value={outH}
          min={1}
          step={1}
          title={tr(
            "Output size in pixels. Setting it here fixes the output size and crop rectangle instead of the automatic framing."
          )}
          onCommit={(value) => {
            setOptimum({ w: outW, h: value });
            setFixPercent(100);
            void commitSize(outW, value);
          }}
        />
        <span className="pt-create-unit">{tr("pixels")}</span>
        <span className="pt-create-label">{tr("Scale:")}</span>
        <PtNumberField
          value={fixPercent}
          min={1}
          max={400}
          step={1}
          title={tr("Scales the output relative to the optimum size computed by Align (100% = optimum size).")}
          onCommit={commitFixPercent}
        />
        <span className="pt-create-unit">{tr("% of optimum size")}</span>
      </div>

      <div className="pt-create-row">
        <span className="pt-create-label">{tr("File format:")}</span>
        <PtDropdown
          ariaLabel={tr("File format:")}
          value={format}
          options={AUDITED_FORMAT_ENTRIES.map((entry) => ({
            value: entry.value,
            label: tr(entry.label),
          }))}
          onChange={(value) => {
            setExportLegacyQtvr(value === "qtvr_legacy");
            if (value !== "qtvr_legacy") setExportFormat(value as CreateFormat);
          }}
          title={tr(
            "Lists the formats the engine can write. The main output uses the picked format (PNG, PNG 16-bit, JPEG, TIFF, EXR, JPEG XL, JPEG XL 16-bit, JPEG 2000); the QTVR entry adds the legacy .mov + .equirect.jpg sidecars (spherical 2:1 output only)."
          )}
        />
        <span className="pt-create-label">{tr("Settings:")}</span>
        <span
          className="pt-create-settings"
          title={tr(
            "Summary of the engine's actual output settings for the selected format. JPEG quality and TIFF bit depth/compression are adjustable via Settings…"
          )}
        >
          <a
            className="pt-link"
            role="button"
            tabIndex={0}
            title={tr(
              "Summary of the engine's actual output settings for the selected format. JPEG quality and TIFF bit depth/compression are adjustable via Settings…"
            )}
          >
            {/* Locale-neutral on purpose: the summary embeds
                dynamic values (JPEG quality, TIFF compression) so it has no
                stable translation key — wrapping it in tr() used to leak the
                dev-only "[missing:xx]" marker into es/fr builds. */}
            {formatSettingsSummary(format, formatOptions)}
          </a>
          {format === "jpeg" || format === "tiff" ? (
            <a
              className="pt-link"
              role="button"
              tabIndex={0}
              onClick={() => setOptionsOpen(true)}
            >
              {tr("Settings…")}
            </a>
          ) : null}
          <span className="pt-create-info" aria-hidden="true">
            ⓘ
          </span>
        </span>
      </div>

      {optionsOpen && (format === "jpeg" || format === "tiff") ? (
        <CreateFormatOptionsDialog
          format={format}
          options={formatOptions}
          onApply={(next) => {
            setExportFormatOptions(next);
            setOptionsOpen(false);
          }}
          onClose={() => setOptionsOpen(false)}
        />
      ) : null}

      <div className="pt-create-row">
        <span className="pt-create-label">{tr("Output file:")}</span>
        <input
          className="pt-input pt-create-path"
          value={exportOutPath}
          readOnly
          placeholder={tr("(defaults next to the project file)")}
          aria-label={tr("Output file")}
        />
        <label className="pt-checkbox-row" title={tr("Use the default output location")}>
          <input
            type="checkbox"
            checked={useDefaultPath}
            onChange={(event) => setExportOutPath(event.target.checked ? "" : exportOutPath)}
          />
          <span>{tr("Use default")}</span>
        </label>
        <PtButton onClick={() => void browseOutput()}>{tr("Browse...")}</PtButton>
        <PtButton disabled={!latestOutputPath && !exportOutPath.trim()} onClick={() => void viewOutput()}>
          {tr("View...")}
        </PtButton>
      </div>

      <div className="pt-create-row">
        <span className="pt-create-label">{tr("Output:")}</span>
        <PtCheckbox label={tr("Blended panorama")} checked onChange={() => {}} title={tr("The blended panorama is always written.")} />
        <PtCheckbox
          label={tr("Individual layers")}
          checked={exportIndividualLayers}
          onChange={(checked) => setExportIndividualLayers(checked)}
          title={tr(
            "Additionally writes an individual-layers bundle next to the main output: warped per-image 16-bit TIFF layers (rgb + alpha), patches, project masks, and a manifest.json (the external-editor round-trip format)."
          )}
        />
        <PtCheckbox
          label={tr("Exposure planes")}
          checked={project.output?.blend_planes ?? false}
          disabled={exportFormat !== "tiff"}
          onChange={(checked) => void setBlendPlanes(checked)}
          title={
            exportFormat === "tiff"
              ? tr(
                  "Additionally writes one full-canvas 8-bit TIFF per exposure group next to the panorama (<name>_exposure_<n>.tif). Group bracketed exposures into separate exposure planes for HDR workflows; without bracketing a single plane is written. With Individual layers enabled, the planes are also added to the layers bundle as named layers (Exposure 1, Exposure 2, ...)."
                )
              : tr("Exposure planes are only available for TIFF output.")
          }
        />
        <PtCheckbox
          label={tr("HDR exposure planes")}
          checked={project.output?.hdr_blend_planes ?? false}
          disabled={exportFormat !== "tiff" && exportFormat !== "exr"}
          onChange={(checked) => void setHdrBlendPlanes(checked)}
          title={
            exportFormat === "tiff" || exportFormat === "exr"
              ? tr(
                  "Save the exposure planes, converted to HDR format. The luminances will match those of the merged HDR panorama: one full-canvas 32-bit-float radiance TIFF per exposure group (<name>_exposure_<n>.tif). Use the Exposure/HDR tab's merge selector to merge the planes into the panorama."
                )
              : tr("HDR exposure planes are only available for TIFF or EXR output.")
          }
        />
      </div>

      {qtvrUnsupported ? (
        <div className="pt-create-warning" data-testid="qtvr-unsupported-warning" role="alert">
          {tr(
            "Legacy QTVR sidecars require spherical 2:1 equirectangular output — the current project will fail the sidecar step."
          )}
        </div>
      ) : null}

      <div className="pt-create-row pt-create-actions">
        <PtButton
          variant="default"
          disabled={!canCreate}
          title={
            canCreate
              ? undefined
              : tr("Need at least 2 enabled images to create a panorama")
          }
          onClick={() => void props.commandActions.job_create(exportOutPath.trim() || null)}
        >
          {tr("Create Panorama")}
        </PtButton>
        <PtButton
          disabled={!canCreate}
          title={
            canCreate
              ? tr("Saves the project and queues it in the Batch Stitcher.")
              : tr("Need at least 2 enabled images to create a panorama")
          }
          onClick={() => void props.commandActions.save_and_send_to_batch_stitcher()}
        >
          {tr("Save and send to Batch Stitcher")}
        </PtButton>
        <span className="pt-create-gpu-note">
          {tr("GPU acceleration: {mode}", {
            mode: tr(gpuModeLabel(projectState?.preferences?.gpu_default)),
          })}{" "}
          <a
            className="pt-link"
            role="button"
            tabIndex={0}
            onClick={openAdvancedPreferences}
          >
            {tr("Settings...")}
          </a>
        </span>
      </div>

      {latestOutputPath ? (
        <div className="pt-create-lastoutput" data-testid="create-last-output">
          {tr("Last output: {path}", { path: latestOutputPath })}
        </div>
      ) : null}

      <div className="pt-section-header">
        <h2>{tr("Advanced")}</h2>
      </div>
      <div className="pt-create-advanced">
        <div className="pt-create-include">
          <div className="pt-field-label">{tr("Include images:")}</div>
          <div className="pt-create-include-list" role="list">
            {project.images.map((image, index) => (
              <div key={image.id} className="pt-create-include-row" role="listitem">
                <div className="pt-create-include-num">{index + 1}</div>
                <PtCheckbox
                  label={fileNameOf(image.image.path)}
                  checked={image.enabled}
                  onChange={(checked) => {
                    void appInvoke<ProjectStateResponse>("project_set_image_enabled", {
                      image_id: image.id,
                      enabled: checked,
                    })
                      .then(applyProjectState)
                      .catch((error) => setError(String(error)));
                  }}
                />
              </div>
            ))}
          </div>
        </div>
        <div className="pt-create-advanced-main">
          <div className="pt-create-row">
            <span className="pt-create-label">{tr("Interpolator:")}</span>
            <PtDropdown
              value="default"
              disabled
              title={tr(
                "The engine selects the resampling per projection; no interpolator override exists on the create path."
              )}
              options={[{ value: "default", label: tr("Default") }]}
              onChange={() => {}}
            />
            <PtButton
              title={tr("Restores the default advanced settings")}
              onClick={() => {
                setFixPercent(100);
                void commitSize(effectiveOptimum.w, effectiveOptimum.h);
                void setColorProfile("srgb");
                setExportLegacyQtvr(false);
                setExportOutPath("");
              }}
            >
              {tr("Restore defaults")}
            </PtButton>
          </div>
          <div className="pt-create-row">
            <span className="pt-create-label">{tr("Output color space:")}</span>
            <PtDropdown
              ariaLabel={tr("Output color space:")}
              value={LDR_COLORSPACE_OPTIONS.some((option) => option.value === ldrProfile)
                ? ldrProfile
                : "srgb"}
              options={LDR_COLORSPACE_OPTIONS.map((option) => ({
                value: option.value,
                label: tr(option.label),
              }))}
              onChange={(value) => void setColorProfile(value)}
              title={tr("Sets the color profile written into the output file.")}
            />
          </div>
          <div className="pt-create-row">
            <span className="pt-create-label">{tr("Dithering:")}</span>
            <PtDropdown
              ariaLabel={tr("Dithering:")}
              value={formatOptions.dither}
              options={DITHER_OPTIONS.map((option) => ({
                value: option.value,
                label: tr(option.label),
              }))}
              onChange={(value) =>
                setExportFormatOptions({ ...formatOptions, dither: value as CreateDitherChoice })
              }
              title={tr(
                "8-bit output dithering. 'Default' keeps the project setting (off = historical rounding); an explicit choice is sent with the create job."
              )}
            />
          </div>
          <div className="pt-create-row">
            <span className="pt-create-label" />
            <PtCheckbox
              label={tr("Use source image color space if possible")}
              checked
              disabled
              onChange={() => {}}
              title={tr(
                "The color pipeline always starts from the source images' color space; the dropdown selects the output conversion."
              )}
            />
          </div>
        </div>
      </div>
    </div>
  );
}

/** Per-format "Settings…" dialog for the Create flow. JPEG gets
 * quality; TIFF gets bit depth + compression; EXR/PNG have no adjustable
 * options (EXR always renders 32-bit float with Zip compression). */
function CreateFormatOptionsDialog(props: {
  format: CreateFormat;
  options: CreateFormatOptionsState;
  onApply: (next: CreateFormatOptionsState) => void;
  onClose: () => void;
}) {
  const tr = useTr();
  const [draft, setDraft] = React.useState<CreateFormatOptionsState>(props.options);

  const frame: PtWindowProps["frame"] = {
    x: 260,
    y: 200,
    width: 380,
    height: 180,
    z: 80,
    open: true,
  };

  return (
    <PtWindow
      id="create_format_options"
      title={tr("Format settings")}
      frame={frame}
      topZ={80}
      onFocus={() => {}}
      onClose={props.onClose}
      onMove={() => {}}
      onResize={() => {}}
    >
      <div className="pt-expset" data-testid="create-format-options-dialog">
        {props.format === "jpeg" ? (
          <div className="pt-expset-row">
            <span className="pt-expset-label">{tr("JPEG quality:")}</span>
            <PtNumberField
              value={draft.jpegQuality}
              min={1}
              max={100}
              step={1}
              onCommit={(value) =>
                setDraft((current) => ({ ...current, jpegQuality: value }))
              }
              title={tr("JPEG encoder quality 1-100 (default 95).")}
            />
          </div>
        ) : null}
        {props.format === "jpeg" ? (
          <div className="pt-expset-row">
            <span className="pt-expset-label">{tr("Chroma subsampling:")}</span>
            <PtDropdown
              value={draft.jpegChroma}
              options={[
                { value: "444", label: tr("4:4:4 (best quality)") },
                { value: "422", label: "4:2:2" },
                { value: "420", label: tr("4:2:0 (smallest file)") },
              ]}
              onChange={(value) =>
                setDraft((current) => ({
                  ...current,
                  jpegChroma: value as CreateFormatOptionsState["jpegChroma"],
                }))
              }
              title={tr("Colour resolution of the JPEG; 4:4:4 keeps full colour detail.")}
            />
          </div>
        ) : null}
        {props.format === "tiff" ? (
          <>
            <div className="pt-expset-row">
              <span className="pt-expset-label">{tr("Bit depth:")}</span>
              <PtDropdown
                value={String(draft.tiffBitDepth)}
                options={[
                  { value: "8", label: tr("8 bits/channel") },
                  { value: "16", label: tr("16 bits/channel") },
                ]}
                onChange={(value) =>
                  setDraft((current) => ({
                    ...current,
                    tiffBitDepth: value === "16" ? 16 : 8,
                  }))
                }
                title={tr(
                  "16-bit output renders through the engine's 16-bit pipeline path."
                )}
              />
            </div>
            <div className="pt-expset-row">
              <span className="pt-expset-label">{tr("Compression:")}</span>
              <PtDropdown
                value={draft.tiffCompression}
                options={[
                  { value: "none", label: tr("None") },
                  { value: "lzw", label: "LZW" },
                  { value: "zip", label: "ZIP (deflate)" },
                ]}
                onChange={(value) =>
                  setDraft((current) => ({
                    ...current,
                    tiffCompression: value as CreateFormatOptionsState["tiffCompression"],
                  }))
                }
                title={tr(
                  "Compression applies to 16-bit output; 8-bit TIFF is written uncompressed."
                )}
              />
            </div>
          </>
        ) : null}
        <div className="pt-expset-buttons">
          <PtButton
            variant="default"
            onClick={() =>
              props.onApply({
                ...draft,
                jpegQuality: Math.min(100, Math.max(1, Math.round(draft.jpegQuality))),
              })
            }
          >
            {tr("OK")}
          </PtButton>
          <PtButton onClick={props.onClose}>{tr("Cancel")}</PtButton>
        </div>
      </div>
    </PtWindow>
  );
}
