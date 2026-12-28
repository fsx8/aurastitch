/** "Export": the format, the size, the file, and the button that writes it. */

import React from "react";
import { forgetExportChoice, DEFAULT_EXPORT_CHOICE } from "../../../app/exportPreference";
import { useAppStore, useAppStoreApi } from "../../../app/store";
import type { ProjectStateResponse } from "../../../app/types";
import type { CommandActions } from "../../../commands/types";
import { useI18n, useTr } from "../../../i18n";
import { pathBaseName, pathDirName } from "../../../lib/paths";
import { appInvoke } from "../../../runtime";
import {
  AUDITED_FORMAT_ENTRIES,
  DITHER_OPTIONS,
  type CreateDitherChoice,
  type CreateFormat,
  type CreateFormatOptionsState,
} from "../../panels/CreatePanoramaPanel";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { LiveSlider } from "../controls/LiveSlider";
import { Segmented } from "../controls/Segmented";
import { Choice, More, Tick } from "../groups/fields";
import type { StageIdle } from "../stage/StageIdle";
import { LDR_COLORSPACE_OPTIONS, pickOutputFile, writtenName } from "./output";
import { partOf, PARTS, sizePart } from "./size";
import { useCropGaps } from "./stageGaps";
import "../groups/groups.css";
import "./export.css";

type Kind = "jpeg" | "tiff" | "png" | "psd";

const KINDS: Record<Kind, CreateFormat[]> = {
  jpeg: ["jpeg"],
  tiff: ["tiff"],
  png: ["png", "png16"],
  psd: ["psd", "psb"],
};

export function ExportColumn(props: {
  projectState: ProjectStateResponse;
  commits: EditorCommits;
  commandActions: CommandActions;
  included: number;
  idle: StageIdle;
  onCleanCrop: () => void;
}) {
  const tr = useTr();
  const { locale } = useI18n();
  const { commits, commandActions } = props;
  const { project, project_path: projectPath } = props.projectState;
  const format = useAppStore((store) => store.exportFormat);
  const options = useAppStore((store) => store.exportFormatOptions);
  const layers = useAppStore((store) => store.exportIndividualLayers);
  const qtvr = useAppStore((store) => store.exportLegacyQtvr);
  const outPath = useAppStore((store) => store.exportOutPath);
  const outDir = useAppStore((store) => store.exportOutDir);
  const lastResult = useAppStore((store) => store.selectedJobDetail?.result_json ?? null);
  const store = useAppStoreApi().getState();
  const gaps = useCropGaps(props.idle);
  // Never saved: the panorama goes beside the first photo.
  const firstPhoto = project.images[0]?.image.path;
  const folder = projectPath ? "" : outDir || pathDirName(firstPhoto ?? "");

  const setOptions = (change: Partial<CreateFormatOptionsState>) =>
    store.setExportFormatOptions({ ...options, ...change });
  const setFormat = (next: CreateFormat) => {
    store.setExportLegacyQtvr(false);
    store.setExportFormat(next);
  };

  const kind = qtvr
    ? null
    : ((Object.keys(KINDS) as Kind[]).find((key) => KINDS[key].includes(format)) ?? null);

  const { editor, output, metadata } = project;
  const crop = editor.crop_rect ?? null;
  const now = {
    width: crop ? crop.width : editor.output_width,
    height: crop ? crop.height : editor.output_height,
  };
  const { full, part } = sizePart(projectPath ?? "", now);
  const resize = (width: number, height: number) => {
    if (!(width >= 1 && height >= 1)) return;
    void commits.run("editor_set_output_size", {
      width: Math.round(width),
      height: Math.round(height),
      cropped: true,
    });
  };
  const number = (value: number) => value.toLocaleString(locale === "pseudo" ? "en" : locale);

  const profile = output?.ldr_profile ?? output?.colorspace ?? "srgb";
  const setMetadata = (change: object) =>
    void commits.run("metadata_set_output", {
      use_source_gps: metadata?.use_source_gps ?? null,
      use_source_orientation: metadata?.use_source_orientation ?? null,
      resolution_ppi: metadata?.resolution_ppi ?? null,
      ...change,
    });

  const lastPath = React.useMemo(() => {
    try {
      return (JSON.parse(lastResult ?? "null") as { output_path?: string } | null)?.output_path;
    } catch {
      return undefined;
    }
  }, [lastResult]);

  const choosePath = async () => {
    try {
      const picked = await pickOutputFile(format, tr("Output file"));
      if (picked) store.setExportOutPath(picked);
    } catch (error) {
      store.setError(String(error));
    }
  };

  const defaults = () => {
    store.setExportFormat(DEFAULT_EXPORT_CHOICE.exportFormat);
    store.setExportFormatOptions(DEFAULT_EXPORT_CHOICE.exportFormatOptions);
    store.setExportIndividualLayers(DEFAULT_EXPORT_CHOICE.exportIndividualLayers);
    store.setExportLegacyQtvr(false);
    store.setExportOutPath("");
    store.setExportOutDir("");
    forgetExportChoice();
  };

  const label = qtvr
    ? "QTVR"
    : format === "jpeg"
      ? "JPEG"
      : format === "png16"
        ? "PNG"
        : format === "jxl16"
          ? "JXL"
          : format.toUpperCase();
  const others = AUDITED_FORMAT_ENTRIES.filter((entry) =>
    ["exr", "jxl", "jxl16", "jp2", "qtvr_legacy"].includes(entry.value),
  );
  const enough = props.included >= 2;

  return (
    <>
      <div className="pw-scroll">
        <section className="pw-sec">
          <Segmented
            label={tr("File format:")}
            className="pw-wide"
            choices={[
              { value: "jpeg", label: "JPEG" },
              { value: "tiff", label: "TIFF" },
              { value: "png", label: "PNG" },
              { value: "psd", label: "PSD", title: tr("Photoshop document") },
            ]}
            value={kind}
            onChange={(next: Kind) => setFormat(KINDS[next][0])}
          />
          {kind === null ? (
            <p>
              {tr(others.find((e) => e.value === (qtvr ? "qtvr_legacy" : format))?.label ?? "")}
            </p>
          ) : null}
          {kind === "jpeg" ? (
            <LiveSlider
              label={tr("Quality")}
              unit=""
              value={options.jpegQuality}
              min={1}
              max={100}
              step={1}
              onLive={() => {}}
              onCommit={(value) => setOptions({ jpegQuality: Math.round(value) })}
            />
          ) : null}
          {kind === "tiff" ? (
            <>
              <Choice
                label={tr("Bit depth:")}
                value={String(options.tiffBitDepth)}
                options={[
                  ["8", tr("8 bits/channel")],
                  ["16", tr("16 bits/channel")],
                ]}
                onChange={(value) => setOptions({ tiffBitDepth: value === "16" ? 16 : 8 })}
              />
              {options.tiffBitDepth === 16 ? (
                <Choice
                  label={tr("Compression:")}
                  value={options.tiffCompression}
                  options={[
                    ["none", tr("None")],
                    ["lzw", "LZW"],
                    ["zip", "ZIP (deflate)"],
                  ]}
                  onChange={(tiffCompression) => setOptions({ tiffCompression })}
                />
              ) : null}
            </>
          ) : null}
          {kind === "png" ? (
            <Choice
              label={tr("Bit depth:")}
              value={format}
              options={[
                ["png", tr("8 bits/channel")],
                ["png16", tr("16 bits/channel")],
              ]}
              onChange={(next) => setFormat(next as CreateFormat)}
            />
          ) : null}
          {kind === "psd" ? (
            <Tick
              label={tr("Large document (PSB)")}
              title={tr("Needed beyond 30,000 pixels on a side or 2 GB.")}
              checked={format === "psb"}
              onChange={(large) => setFormat(large ? "psb" : "psd")}
            />
          ) : null}
          {kind === "jpeg" && gaps ? (
            <div className="pw-export-note" role="status">
              <p>{tr("A JPEG cannot be transparent, so the empty parts are filled.")}</p>
              <button type="button" className="pw-btn" onClick={props.onCleanCrop}>
                {tr("Crop to clean edges")}
              </button>
            </div>
          ) : null}
        </section>

        <section className="pw-sec">
          <h2>
            {tr("Size")}
            <small>{`${number(now.width)} \u00d7 ${number(now.height)}`}</small>
          </h2>
          <Segmented
            label={tr("Size")}
            className="pw-wide"
            choices={[
              { value: "1", label: tr("Full") },
              { value: "0.5", label: tr("Half") },
              { value: "0.25", label: tr("Quarter") },
            ]}
            value={String(part)}
            onChange={(next) => {
              const size = partOf(full, PARTS.find((value) => String(value) === next) ?? 1);
              resize(size.width, size.height);
            }}
          />
        </section>

        <section className="pw-sec">
          <div className="pw-fact">
            <span>{tr("Save in")}</span>
            <span title={outPath || folder || undefined}>
              {outPath
                ? writtenName(pathBaseName(outPath), format)
                : folder
                  ? pathBaseName(folder)
                  : tr("The project's folder")}
            </span>
          </div>
          <div className="pw-export-buttons">
            <button type="button" className="pw-btn" onClick={() => void choosePath()}>
              {tr("Browse...")}
            </button>
            {outPath ? (
              <button
                type="button"
                className="pw-btn pw-quiet"
                onClick={() => store.setExportOutPath("")}
              >
                {tr("Use default")}
              </button>
            ) : null}
            {lastPath ? (
              <button
                type="button"
                className="pw-btn pw-quiet"
                onClick={() =>
                  void appInvoke("open_path", { path: lastPath }).catch((error) =>
                    store.setError(String(error)),
                  )
                }
              >
                {tr("Show last export")}
              </button>
            ) : null}
          </div>
        </section>

        <section className="pw-sec">
          <h2>{tr("File")}</h2>
          <Choice
            stacked
            label={tr("Colour space")}
            value={LDR_COLORSPACE_OPTIONS.some((o) => o.value === profile) ? profile : "srgb"}
            options={LDR_COLORSPACE_OPTIONS.map((o) => [o.value, tr(o.label)])}
            onChange={(ldr_profile) =>
              void commits.run("project_set_output_color_profiles", {
                ldr_profile,
                hdr_profile: null,
              })
            }
          />
          <Choice
            label={tr("Dithering")}
            value={options.dither}
            options={DITHER_OPTIONS.map((o) => [o.value, tr(o.label)])}
            onChange={(dither: CreateDitherChoice) => setOptions({ dither })}
          />
          <Tick
            label={tr("Write location")}
            checked={metadata?.use_source_gps !== false}
            onChange={(on) => setMetadata({ use_source_gps: on ? null : false })}
          />
          <Tick
            label={tr("Also write each photo as a layer")}
            title={tr(
              "Additionally writes an individual-layers bundle next to the main output: warped per-image 16-bit TIFF layers (rgb + alpha), patches, project masks, and a manifest.json (the external-editor round-trip format).",
            )}
            checked={layers}
            onChange={store.setExportIndividualLayers}
          />
          <Tick
            label={tr("Also write exposure planes")}
            title={
              format === "tiff"
                ? tr("One TIFF for each exposure next to the panorama.")
                : tr("Exposure planes are only available for TIFF output.")
            }
            checked={output?.blend_planes ?? false}
            disabled={format !== "tiff"}
            onChange={(enabled) => void commits.run("project_set_output_blend_planes", { enabled })}
          />
        </section>

        <section className="pw-sec">
          <More label={tr("File details")}>
            <Tick
              label={tr("Use orientation data of source images")}
              checked={metadata?.use_source_orientation !== false}
              onChange={(on) => setMetadata({ use_source_orientation: on ? null : false })}
            />
            <label className="pw-field">
              <span>{tr("Resolution:")}</span>
              <input
                key={metadata?.resolution_ppi ?? 300}
                className="pw-input"
                type="number"
                min={1}
                defaultValue={metadata?.resolution_ppi ?? 300}
                title={tr("Informational output resolution; the engine never resamples from it.")}
                onBlur={(event) => {
                  const value = Math.round(Number(event.currentTarget.value));
                  if (value >= 1 && value !== (metadata?.resolution_ppi ?? 300)) {
                    setMetadata({ resolution_ppi: value });
                  }
                }}
              />
              <span>ppi</span>
            </label>
          </More>
        </section>

        <section className="pw-sec">
          <More open={kind === null}>
            <Choice
              stacked
              label={tr("Other format")}
              value={kind === null ? (qtvr ? "qtvr_legacy" : format) : ""}
              options={[
                ["", tr("None")],
                ...others.map((entry): [string, string] => [entry.value, tr(entry.label)]),
              ]}
              onChange={(next) => {
                if (next === "qtvr_legacy") store.setExportLegacyQtvr(true);
                else setFormat(next ? (next as CreateFormat) : "jpeg");
              }}
            />
            {kind === "jpeg" ? (
              <Choice
                label={tr("Chroma subsampling:")}
                stacked
                value={options.jpegChroma}
                options={[
                  ["444", tr("4:4:4 (best quality)")],
                  ["422", "4:2:2"],
                  ["420", tr("4:2:0 (smallest file)")],
                ]}
                onChange={(jpegChroma) => setOptions({ jpegChroma })}
              />
            ) : null}
            {qtvr && !(editor.projection === "spherical" && now.width === now.height * 2) ? (
              <p role="alert">
                {tr(
                  "Legacy QTVR sidecars require spherical 2:1 equirectangular output — the current project will fail the sidecar step.",
                )}
              </p>
            ) : null}
            {(["width", "height"] as const).map((side) => (
              <label className="pw-field" key={side}>
                <span>{side === "width" ? tr("Width") : tr("Height")}</span>
                <input
                  key={now[side]}
                  className="pw-input"
                  type="number"
                  min={1}
                  defaultValue={now[side]}
                  onBlur={(event) => {
                    const value = Number(event.currentTarget.value);
                    if (value === now[side]) return;
                    resize(
                      side === "width" ? value : now.width,
                      side === "height" ? value : now.height,
                    );
                  }}
                />
              </label>
            ))}
            <Tick
              label={tr("HDR exposure planes")}
              checked={output?.hdr_blend_planes ?? false}
              disabled={format !== "tiff" && format !== "exr"}
              onChange={(enabled) =>
                void commits.run("project_set_output_hdr_blend_planes", { enabled })
              }
            />
            <button
              type="button"
              className="pw-btn"
              disabled={!enough}
              onClick={() => void commandActions.save_and_send_to_batch_stitcher()}
            >
              {tr("Save and send to Batch Stitcher")}
            </button>
            <button type="button" className="pw-btn pw-quiet" onClick={defaults}>
              {tr("Restore defaults")}
            </button>
          </More>
        </section>
      </div>
      <div className="pw-export-foot">
        <button
          type="button"
          className="pw-btn pw-primary"
          disabled={!enough}
          onClick={() => void commandActions.job_create(outPath.trim() || null)}
        >
          {tr("Export {format}", { format: label })}
        </button>
        {enough ? null : <p>{tr("Need at least 2 enabled images to create a panorama")}</p>}
      </div>
    </>
  );
}
