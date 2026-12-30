/** The settings of Frame: projection, horizon and crop. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useI18n, useTr } from "../../../i18n";
import { normalizeProjectionId } from "../../renderer/interop";
import type { PeEngine } from "../../renderer/PeEngine";
import { LiveSlider } from "../controls/LiveSlider";
import { Segmented } from "../controls/Segmented";
import { type CropFit, usePictureState } from "../pictureState";
import type { StageIdle } from "../stage/StageIdle";
import { type Framing, sameCrop } from "../stage/useFraming";
import { COMPRESSION } from "./projections";
import { ProjectionTiles } from "./ProjectionTiles";

const SHAPES: ReadonlyArray<{ label: string; value: number }> = [
  { label: "2:1", value: 2 },
  { label: "16:9", value: 16 / 9 },
  { label: "3:2", value: 3 / 2 },
  { label: "3:1", value: 3 },
  { label: "1:1", value: 1 },
];

export function FrameColumn(props: {
  projectState: ProjectStateResponse;
  engine: PeEngine | null;
  framing: Framing;
  idle: StageIdle;
  /** The photos have no places yet. */
  disabled: boolean;
  /** Their places belong to the project as it is. */
  current: boolean;
  onAutomatic: (what: "horizon" | "all") => void;
}) {
  const tr = useTr();
  const { engine, framing, disabled } = props;
  const editor = props.projectState.project.editor;
  const projection = normalizeProjectionId(editor.projection);
  const compression = COMPRESSION[projection];
  const rotation = [editor.global_yaw_deg, editor.global_pitch_deg, editor.global_roll_deg];
  // Turning to the side leaves the horizon level.
  const level = Math.abs(rotation[1]) < 0.05 && Math.abs(rotation[2]) < 0.05;

  const turnSlider = (axis: 0 | 1 | 2, label: string, reach: number, limit: number) => (
    <LiveSlider
      label={label}
      unit="°"
      value={rotation[axis]}
      min={-reach}
      max={reach}
      numberMin={-limit}
      numberMax={limit}
      step={0.1}
      disabled={disabled || !engine}
      onHold={(held) => engine?.holdFit(held)}
      onLive={(value) => {
        const next = engine?.currentView().rotation;
        if (!engine || !next) return;
        const turned: [number, number, number] = [next[0], next[1], next[2]];
        turned[axis] = value;
        engine.setLive({ rotation: turned });
      }}
      onCommit={() => {
        const now = engine?.currentView().rotation;
        if (engine && now) void engine.commitLive(() => framing.turn(...now));
      }}
      follow={(show) =>
        engine?.subscribeLive(() => show(engine.currentView().rotation[axis])) ?? (() => {})
      }
    />
  );

  return (
    <>
      <section className="pw-sec">
        <h2>{tr("Projection")}</h2>
        <ProjectionTiles
          projection={projection}
          idle={props.idle}
          disabled={disabled}
          onChange={framing.setProjection}
        />
        {compression ? (
          <LiveSlider
            label={tr("Compression")}
            unit="%"
            value={editor.projection_settings?.[compression] ?? 0}
            min={0}
            max={1}
            step={0.01}
            scale={100}
            disabled={disabled || !engine}
            onHold={(held) => engine?.holdFit(held)}
            onLive={(value) => engine?.setLive({ compression: { [compression]: value } })}
            onCommit={(value) => void engine?.commitLive(() => framing.setCompression(value))}
          />
        ) : null}
      </section>
      <section className="pw-sec">
        <h2>
          {tr("Horizon")}
          {level ? (
            <small>{tr("Levelled")}</small>
          ) : (
            <button
              type="button"
              className="pw-link"
              disabled={disabled || !props.current}
              onClick={() => props.onAutomatic("horizon")}
            >
              {tr("Back to level")}
            </button>
          )}
        </h2>
        {turnSlider(2, tr("Rotate"), 15, 180)}
        {turnSlider(1, tr("Look up or down"), 25, 90)}
        {turnSlider(0, tr("Turn"), 60, 180)}
      </section>
      <CropSection {...props} />
      <section className="pw-sec">
        <button
          type="button"
          className="pw-link"
          disabled={disabled || !props.current}
          onClick={() => props.onAutomatic("all")}
        >
          {tr("Back to automatic")}
        </button>
      </section>
    </>
  );
}

function CropSection(props: {
  projectState: ProjectStateResponse;
  engine: PeEngine | null;
  framing: Framing;
  disabled: boolean;
}) {
  const tr = useTr();
  const { locale } = useI18n();
  const { engine, framing, disabled } = props;
  const editor = props.projectState.project.editor;
  const crop = editor.crop_rect ?? {
    x: 0,
    y: 0,
    width: editor.output_width,
    height: editor.output_height,
  };
  // Only the choice itself renders; its crop changes with every live turn.
  const fit = usePictureState((state): CropFit => {
    const kept = state.cropFit;
    return kept && (kept.fit !== "free" || sameCrop(kept.crop, crop)) ? kept.fit : "free";
  });
  const shape = usePictureState((state) => state.cropShape);
  const editingCrop = usePictureState((state) => state.editingCrop);
  const setEditingCrop = usePictureState((state) => state.setEditingCrop);

  React.useEffect(() => {
    if (!editingCrop) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setEditingCrop(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [editingCrop, setEditingCrop]);

  const sizeRef = React.useRef<HTMLElement | null>(null);
  const size = React.useCallback(
    (rect: { width: number; height: number }) => {
      const language = locale === "pseudo" ? "en" : locale;
      return `${rect.width.toLocaleString(language)} × ${rect.height.toLocaleString(language)}`;
    },
    [locale],
  );
  React.useEffect(
    () =>
      engine?.subscribeLive(() => {
        if (sizeRef.current) sizeRef.current.textContent = size(engine.cropOrCanvas);
      }),
    [engine, size],
  );
  const text = size(crop);
  React.useEffect(() => {
    if (sizeRef.current) sizeRef.current.textContent = text;
  }, [text]);

  const choices: Array<{ value: CropFit; label: string; title: string }> = [
    {
      value: "clean",
      label: tr("Clean edges"),
      title: tr("The largest crop without empty edges"),
    },
    { value: "all", label: tr("Everything"), title: tr("All photos to their outer edges") },
    { value: "free", label: tr("Free"), title: tr("Drag the frame on the picture") },
  ];
  return (
    <section className="pw-sec">
      <h2>
        {tr("Crop")}
        <small ref={sizeRef} />
      </h2>
      <Segmented
        label={tr("Crop")}
        choices={choices}
        value={fit}
        onChange={framing.setFit}
        disabled={disabled}
        className="pw-wide"
      />
      <button
        type="button"
        className="pw-link"
        disabled={disabled || !engine}
        onClick={() => setEditingCrop(!editingCrop)}
      >
        {editingCrop ? tr("Done adjusting crop") : tr("Adjust crop on picture")}
      </button>
      <label className="pw-field">
        <span>{tr("Shape")}</span>
        <select
          className="pw-select"
          disabled={disabled}
          value={shape === null ? "" : String(shape)}
          onChange={(event) =>
            framing.setShape(event.currentTarget.value ? Number(event.currentTarget.value) : null)
          }
        >
          <option value="">{tr("Any")}</option>
          {SHAPES.map((entry) => (
            <option key={entry.label} value={String(entry.value)}>
              {entry.label}
            </option>
          ))}
        </select>
      </label>
    </section>
  );
}
