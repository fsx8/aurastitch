/** The settings of "Colour and tone". */

import React from "react";
import type { PhotometricSettingsV1, ProjectOptimizeV1 } from "../../../../app/types";
import { useI18n, useTr } from "../../../../i18n";
import {
  defaultOptimizeDraft,
  parseHdrMergeUsing,
  parseHdrWorkflow,
} from "../../../panels/exposure/photometric/utils";
import { VignetteCurvePreview } from "../../../panels/exposure/photometric/VignetteCurvePreview";
import { ENGINE_TONEMAP_DEFAULTS } from "../../../panoramaEditor/photometricPreview";
import { LiveSlider } from "../../controls/LiveSlider";
import { Segmented } from "../../controls/Segmented";
import { Choice, More, PhotoTicks, Tick } from "../fields";
import { GroupHeader } from "../GroupHeader";
import type { GroupProps } from "../groupProps";
import { type PickTool, usePickState } from "./pickState";
import { RawSection } from "./RawSection";

/** Daylight, where the manual setting starts. */
const DAYLIGHT = 5500;

export function ColourColumn(props: GroupProps) {
  const tr = useTr();
  const { commits, defaults, tone } = props;
  const { project } = props.projectState;
  const { photometric } = project;
  const optimize: ProjectOptimizeV1 = project.optimize ?? defaultOptimizeDraft();
  const photos = project.images;

  const set = (settings: Partial<PhotometricSettingsV1>) =>
    void commits.run("project_set_photometric", { settings: { ...photometric, ...settings } });
  const setOptimize = (settings: Partial<ProjectOptimizeV1>) =>
    void commits.run("project_set_optimize", { settings: { ...optimize, ...settings } });
  const live = (settings: Partial<PhotometricSettingsV1>) =>
    tone.show({ ...photometric, ...settings });

  const manual = photometric.wb_kelvin !== 0;
  const matched = photometric.exposure_comp !== "off";
  const reference = photometric.exposure_reference_id ?? null;
  const left = new Set(photometric.excluded_images ?? []);
  const workflow = photometric.hdr_workflow ?? "none";
  const series = photos.some((photo) => photo.bracket_id);
  const corners = optimize.vignetting;

  return (
    <>
      <GroupHeader
        group="colour"
        project={project}
        defaults={defaults}
        commits={commits}
        automatic={tr("Brightness is matched, and colours stay as shot.")}
      />

      <section className="pw-sec">
        <h2>{tr("White balance")}</h2>
        <Segmented
          label={tr("White balance")}
          className="pw-wide"
          choices={[
            {
              value: "shot",
              label: tr("As shot"),
              title: tr("The white balance that the camera chose"),
            },
            {
              value: "manual",
              label: tr("By temperature"),
              title: tr("One white balance for the whole panorama"),
            },
          ]}
          value={manual ? "manual" : "shot"}
          onChange={(next) => {
            if ((next === "manual") !== manual) {
              set({ wb_kelvin: next === "manual" ? DAYLIGHT : 0, wb_tint: 0 });
            }
          }}
        />
        <LiveSlider
          label={tr("Temperature")}
          unit=" K"
          value={manual ? photometric.wb_kelvin : DAYLIGHT}
          min={2000}
          max={12000}
          numberMin={1000}
          numberMax={40000}
          step={50}
          disabled={!manual}
          onLive={(wb_kelvin) => live({ wb_kelvin })}
          onCommit={(wb_kelvin) => set({ wb_kelvin: Math.round(wb_kelvin) })}
        />
        <LiveSlider
          label={tr("Tint")}
          unit=""
          value={photometric.wb_tint}
          min={-1}
          max={1}
          step={0.01}
          scale={100}
          onLive={(wb_tint) => live({ wb_tint })}
          onCommit={(wb_tint) => set({ wb_tint })}
        />
        <Pick disabled={!props.status.current} />
      </section>

      <section className="pw-sec">
        <h2>{tr("Match the photos")}</h2>
        <Choice
          label={tr("Brightness")}
          value={photometric.exposure_comp}
          options={[
            ["off", tr("As shot")],
            ["on", tr("Match")],
            ["strong", tr("Match strongly")],
          ]}
          onChange={(exposure_comp) => set({ exposure_comp })}
        />
        <Tick
          label={tr("Match the colours too")}
          title={tr("Red, green and blue are matched separately.")}
          checked={photometric.exposure_mode === "rgb"}
          disabled={!matched}
          onChange={(on) => set({ exposure_mode: on ? "rgb" : "scalar" })}
        />
        <Choice
          label={tr("Dark corners")}
          title={tr("Lenses darken the corners of a photo (vignetting).")}
          value={corners}
          options={[
            ["off", tr("Leave")],
            ["auto", tr("Even out")],
            ["estimate", tr("Always even out")],
            ["on", tr("By the lens profile")],
          ]}
          onChange={(vignetting) => setOptimize({ vignetting })}
        />
        <More
          open={
            reference !== null ||
            left.size > 0 ||
            (photometric.vignetting_strength ?? 1) !== 1 ||
            optimize.vignetting_terms !== 3
          }
        >
          <Choice
            label={tr("Match to")}
            value={reference === null ? "" : String(reference)}
            options={[
              ["", tr("All photos")],
              ...photos.map(({ id }, index): [string, string] => [
                String(id),
                tr("Photo {number}", { number: index + 1 }),
              ]),
            ]}
            disabled={!matched}
            onChange={(id) => set({ exposure_reference_id: id === "" ? null : Number(id) })}
          />
          <PhotoTicks
            label={tr("Photos that are matched")}
            photos={photos}
            chosen={new Set(photos.flatMap(({ id }) => (left.has(id) ? [] : [id])))}
            onChange={(chosen) => {
              const out = photos.flatMap(({ id }) => (chosen.includes(id) ? [] : [id]));
              set({ excluded_images: out.length > 0 ? out : null });
            }}
          />
          {corners !== "off" ? (
            <LiveSlider
              label={tr("Strength for dark corners")}
              unit=" %"
              value={photometric.vignetting_strength ?? 1}
              min={0}
              max={2}
              step={0.05}
              scale={100}
              onLive={() => {}}
              onCommit={(vignetting_strength) => set({ vignetting_strength })}
            />
          ) : null}
          {corners === "estimate" || corners === "auto" ? (
            <>
              <Choice
                label={tr("Shape of the curve")}
                value={String(optimize.vignetting_terms)}
                options={[
                  ["2", tr("Simple")],
                  ["3", tr("Exact")],
                ]}
                onChange={(terms) => setOptimize({ vignetting_terms: Number(terms) })}
              />
              <LiveSlider
                label={tr("Smoothing")}
                unit=""
                value={optimize.vignetting_lambda}
                min={0}
                max={1}
                numberMax={100}
                step={0.01}
                onLive={() => {}}
                onCommit={(vignetting_lambda) => setOptimize({ vignetting_lambda })}
              />
            </>
          ) : null}
          {corners !== "off" && project.lens_groups.length > 0 ? (
            <More label={tr("Curves of the lenses")}>
              {project.lens_groups.map((lens) => (
                <VignetteCurvePreview key={lens.id} lensGroupId={lens.id} />
              ))}
            </More>
          ) : null}
        </More>
      </section>

      <section className="pw-sec">
        <h2>{tr("Exposure series")}</h2>
        <Choice
          label={tr("Series")}
          title={tr("Several photos of the same view, some darker and some brighter")}
          value={workflow}
          options={[
            ["none", tr("Do not combine")],
            ["exposure_fusion", tr("Best of each photo")],
            ["merge_to_hdr", tr("HDR with tone curve")],
          ]}
          onChange={(next) => {
            const hdr_workflow = parseHdrWorkflow(next);
            // Merging the planes at export excludes merging the series before.
            set(
              hdr_workflow === "none" ? { hdr_workflow } : { hdr_workflow, hdr_merge_using: null },
            );
          }}
        />
        {workflow === "merge_to_hdr" ? (
          <ToneSection photometric={photometric} set={set} live={live} />
        ) : null}
        <button
          type="button"
          className="pw-btn"
          title={tr("Groups photos that show the same view with other exposures")}
          onClick={() => void commits.run("project_auto_detect_brackets")}
        >
          {series ? tr("Find series again") : tr("Find series")}
        </button>
        <SeriesFound photos={photos} />
        {workflow === "none" && project.output?.hdr_blend_planes ? (
          <Choice
            stacked
            label={tr("Exposure planes at export")}
            value={photometric.hdr_merge_using ?? ""}
            options={[
              ["", tr("Only save them")],
              ["true_hdr", tr("Merge to HDR")],
              ["exposure_fusion", tr("Best of each photo")],
            ]}
            onChange={(next) => set({ hdr_merge_using: parseHdrMergeUsing(next) })}
          />
        ) : null}
      </section>

      <RawSection photometric={photometric} set={set} />
    </>
  );
}

function Pick(props: { disabled: boolean }) {
  const tr = useTr();
  const { locale } = useI18n();
  const { tool, busy, reading, setTool } = usePickState();
  // A tool never stays on when its group is left.
  React.useEffect(() => () => usePickState.getState().setTool(null), []);
  const button = (id: PickTool, label: string) => (
    <button
      type="button"
      className="pw-btn"
      aria-pressed={tool === id}
      disabled={props.disabled}
      onClick={() => setTool(tool === id ? null : id)}
    >
      {label}
    </button>
  );
  const language = locale === "pseudo" ? "en" : locale;
  return (
    <>
      <div className="pw-pair">
        {button("grey", tr("Pick a grey"))}
        {button("read", tr("Read a colour"))}
      </div>
      {tool === null ? null : (
        <div className="pw-reading" role="status">
          {reading ? (
            <>
              <svg aria-hidden="true">
                <rect width="100%" height="100%" fill={`rgb(${reading.rgb8.join(" ")})`} />
              </svg>
              <span>{reading.rgb8.join(" · ")}</span>
              <small
                title={reading.rgb_f32
                  .map((value) =>
                    value.toLocaleString(language, {
                      minimumFractionDigits: 4,
                      maximumFractionDigits: 4,
                    }),
                  )
                  .join(" · ")}
              >
                {reading.preview_mode === "true_hdr" ? "HDR, " : ""}
                {`x ${reading.x_base.toLocaleString(language)}, y ${reading.y_base.toLocaleString(language)}`}
              </small>
            </>
          ) : (
            <p>
              {busy
                ? tr("Reading the colour…")
                : tool === "grey"
                  ? tr("Click something in the picture that should be grey or white.")
                  : tr("Click a place in the picture.")}
            </p>
          )}
        </div>
      )}
    </>
  );
}

function SeriesFound(props: { photos: ReadonlyArray<{ bracket_id?: string | null }> }) {
  const tr = useTr();
  const ids = new Set(props.photos.flatMap(({ bracket_id }) => (bracket_id ? [bracket_id] : [])));
  if (ids.size === 0) return null;
  return <p>{ids.size === 1 ? tr("One series") : tr("{count} series", { count: ids.size })}</p>;
}

function ToneSection(props: {
  photometric: PhotometricSettingsV1;
  set: (settings: Partial<PhotometricSettingsV1>) => void;
  live: (settings: Partial<PhotometricSettingsV1>) => void;
}) {
  const tr = useTr();
  const { photometric, set, live } = props;
  const tonemap = { ...ENGINE_TONEMAP_DEFAULTS, ...photometric.tonemap };
  const slider = (
    key: "exposure" | "contrast" | "saturation" | "gamma" | "white_point",
    label: string,
    shape: { unit?: string; min: number; max: number; step: number; scale?: number },
    title?: string,
  ) => (
    <div title={title}>
      <LiveSlider
        label={label}
        unit={shape.unit ?? ""}
        value={tonemap[key]}
        min={shape.min}
        max={shape.max}
        step={shape.step}
        scale={shape.scale}
        onLive={(value) => live({ tonemap: { ...tonemap, [key]: value } })}
        onCommit={(value) => set({ tonemap: { ...tonemap, [key]: value } })}
      />
    </div>
  );
  return (
    <>
      <Choice
        label={tr("Tone curve")}
        value={tonemap.operator}
        options={[
          ["classic", tr("Natural")],
          ["extended_reinhard", tr("Bright highlights")],
          ["filmic_hable", tr("Like film")],
        ]}
        title={tr("Exact names: Classic, Extended Reinhard, Filmic (Hable)")}
        onChange={(operator) => set({ tonemap: { ...tonemap, operator } })}
      />
      {tonemap.operator === "extended_reinhard"
        ? slider("white_point", tr("White from"), { min: 0.1, max: 20, step: 0.1 })
        : null}
      {slider("exposure", tr("Brightness"), { unit: " EV", min: -4, max: 4, step: 0.05 })}
      {slider("contrast", tr("Contrast"), {
        unit: " %",
        min: 0.25,
        max: 2,
        step: 0.01,
        scale: 100,
      })}
      {slider("saturation", tr("Saturation"), {
        unit: " %",
        min: 0,
        max: 2,
        step: 0.01,
        scale: 100,
      })}
      {slider("gamma", tr("Midtones"), { min: 0.5, max: 4, step: 0.05 }, "Gamma")}
      <Tick
        label={tr("Reduce movement in RAW series")}
        title={tr("Keeps the moment of the first photo of each series.")}
        checked={photometric.hdr_raw_motion_rejection === true}
        onChange={(hdr_raw_motion_rejection) => set({ hdr_raw_motion_rejection })}
      />
    </>
  );
}
