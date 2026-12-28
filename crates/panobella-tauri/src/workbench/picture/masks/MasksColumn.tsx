/** The settings of the Masks mode. */

import React from "react";
import { useAppStore } from "../../../app/store";
import type { ProjectStateResponse } from "../../../app/types";
import { useTr } from "../../../i18n";
import { appInvoke } from "../../../runtime";
import { pickOpenFile, pickSaveFile } from "../../../tauriDialogs";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { LiveSlider } from "../controls/LiveSlider";
import { Segmented } from "../controls/Segmented";
import { loadPhotoThumb } from "../strip/usePhotoThumb";
import { brushSizes, useMaskState } from "./maskState";
import { MaskSuggestions } from "./MaskSuggestions";
import { useMaskKeys } from "./useMaskKeys";

type Photo = ProjectStateResponse["project"]["images"][number];

export function MasksColumn(props: {
  projectState: ProjectStateResponse;
  photo: Photo;
  number: number;
  /** There is a panorama to look at. */
  current: boolean;
  commits: EditorCommits;
}) {
  const tr = useTr();
  const { photo, number, commits } = props;
  const { project } = props.projectState;
  const { photometric, control_point_assistant: points } = project;
  const state = useMaskState();
  const setError = useAppStore((store) => store.setError);
  const { set } = state;
  const { id } = photo;
  const { path } = photo.image;
  const masked = Boolean(project.masks?.[String(id)]);
  const areas = points?.exclusion_rects?.[id] ?? [];
  const copiedNumber = project.images.findIndex((image) => image.id === state.copied) + 1;

  const [known, setKnown] = React.useState<{ path: string; width: number; height: number } | null>(
    null,
  );
  React.useEffect(() => {
    let active = true;
    void loadPhotoThumb(path, id).then((thumb) => {
      if (active && thumb) setKnown({ path, width: thumb.width, height: thumb.height });
    });
    return () => {
      active = false;
    };
  }, [id, path]);
  const size = known?.path === path ? known : null;
  useMaskKeys(size);
  const sizes = brushSizes(size ?? { width: 6000, height: 4000 });

  const load = async () => {
    const [file] = await pickOpenFile({
      title: tr("Load mask PNG"),
      filters: [{ name: "PNG", extensions: ["png"] }],
    });
    if (file) await commits.run("mask_load_png", { image_id: id, path: file });
  };
  const save = async () => {
    const file = await pickSaveFile({
      title: tr("Save mask PNG"),
      defaultPath: `mask_${number}.png`,
      filters: [{ name: "PNG", extensions: ["png"] }],
    });
    if (!file) return;
    // Writes a file and answers with its size, not with the project.
    await appInvoke("mask_save_png", { image_id: id, out_path: file }).catch((error) =>
      setError(String(error)),
    );
  };
  const copy = async () => {
    if (await commits.run("mask_copy", { source_image_id: id })) set({ copied: id });
  };
  const setPoints = (change: Record<string, unknown>) =>
    void commits.run("project_set_control_point_assistant", {
      exclude_from_mask_red: null,
      mask_red_threshold: null,
      missing_pairs_cap: null,
      sensitivity_preset: null,
      generator_plugin: null,
      ...change,
    });
  // Without seams a mask only makes a hole, it does not choose a photo.
  const offerSeams = photometric.seam !== "on" && (masked || state.paint === "keep");

  return (
    <>
      <section className="pw-sec">
        {props.current ? (
          <Segmented
            label={tr("What the stage shows")}
            className="pw-wide"
            choices={[
              { value: "photo", label: tr("Photo {number}", { number }) },
              { value: "result", label: tr("Panorama") },
            ]}
            value={state.result ? "result" : "photo"}
            onChange={(next) => set({ result: next === "result" })}
          />
        ) : null}
        <h2>{tr("Mask in photo {number}", { number })}</h2>
        <p>
          {tr(
            "Paint over what should not appear. The spot is filled from another photo that shows it. Choose the photo below.",
          )}
        </p>
        <Segmented
          label={tr("What the brush does")}
          className="pw-wide pw-paint"
          choices={[
            {
              value: "hide",
              label: tr("Hide"),
              icon: <i data-paint="hide" />,
              title: tr("This part of the photo is not used (R)"),
            },
            {
              value: "keep",
              label: tr("Keep"),
              icon: <i data-paint="keep" />,
              title: tr("This part of the photo is preferred (G)"),
            },
            { value: "erase", label: tr("Erase"), title: tr("Takes the mask away again (E)") },
          ]}
          value={state.tool === "points" ? null : state.paint}
          onChange={(paint) =>
            set({ paint, result: false, tool: state.tool === "points" ? "brush" : state.tool })
          }
        />
        <Segmented
          label={tr("Tool")}
          className="pw-wide"
          choices={[
            { value: "brush", label: tr("Brush"), title: tr("Paint by dragging (D)") },
            {
              value: "fill",
              label: tr("Fill"),
              title: tr("Click inside an outline that you painted (F)"),
            },
          ]}
          value={state.tool === "points" ? null : state.tool}
          onChange={(tool) => set({ tool, result: false })}
        />
        <LiveSlider
          label={tr("Brush size")}
          unit=" px"
          value={Math.min(sizes.largest, state.size ?? sizes.usual)}
          min={4}
          max={sizes.largest}
          step={1}
          onLive={(liveSize) => set({ liveSize })}
          onCommit={(next) => set({ size: next, liveSize: null })}
        />
        <LiveSlider
          label={tr("Hardness")}
          unit=" %"
          value={state.hardness}
          min={0}
          max={1}
          step={0.01}
          scale={100}
          onLive={() => {}}
          onCommit={(hardness) => set({ hardness })}
        />
        <details className="pw-more">
          <summary>{tr("More for the brush")}</summary>
          <LiveSlider
            label={tr("Strength")}
            unit=" %"
            value={state.strength}
            min={0.05}
            max={1}
            step={0.01}
            scale={100}
            onLive={() => {}}
            onCommit={(strength) => set({ strength })}
          />
          <LiveSlider
            label={tr("Colour of the mask")}
            unit=" %"
            value={state.tint}
            min={0.1}
            max={1}
            step={0.01}
            scale={100}
            onLive={(tint) => set({ tint })}
            onCommit={(tint) => set({ tint })}
          />
        </details>
      </section>

      <section className="pw-sec">
        <h2>
          {tr("This mask")}
          {masked ? (
            <button
              type="button"
              className="pw-link"
              onClick={() => void commits.run("mask_clear", { image_id: id })}
            >
              {tr("Clear mask")}
            </button>
          ) : null}
        </h2>
        <div className="pw-pair">
          <button type="button" className="pw-btn" disabled={!masked} onClick={() => void copy()}>
            {tr("Copy")}
          </button>
          <button
            type="button"
            className="pw-btn"
            disabled={copiedNumber === 0}
            title={
              copiedNumber > 0
                ? tr("The mask of photo {number}", { number: copiedNumber })
                : tr("Copy a mask first.")
            }
            onClick={() => void commits.run("mask_paste", { image_id: id })}
          >
            {tr("Paste")}
          </button>
          <button type="button" className="pw-btn" onClick={() => void load()}>
            {tr("Load PNG")}
          </button>
          <button type="button" className="pw-btn" disabled={!masked} onClick={() => void save()}>
            {tr("Save PNG")}
          </button>
        </div>
        <button
          type="button"
          className="pw-btn"
          onClick={() => void commits.run("mask_invert_exclude", { image_id: id })}
        >
          {tr("Swap hidden and visible")}
        </button>
        {offerSeams ? (
          <>
            <p>{tr("With seams, a mask also decides which photo is used where.")}</p>
            <button
              type="button"
              className="pw-btn"
              onClick={() =>
                void commits.run("project_set_photometric", {
                  settings: { ...photometric, seam: "on", seam_mode: "graphcut" },
                })
              }
            >
              {tr("Turn on seams")}
            </button>
          </>
        ) : null}
        <label className="pw-stacked">
          <span>{tr("Where no other photo helps")}</span>
          <select
            className="pw-select"
            value={photometric.mask_behavior === "seam_only" ? "seam_only" : "transparent"}
            onChange={(event) =>
              void commits.run("project_set_photometric", {
                settings: { ...photometric, mask_behavior: event.currentTarget.value },
              })
            }
          >
            <option value="transparent">{tr("Leave hidden parts empty")}</option>
            <option value="seam_only">{tr("Use hidden parts anyway")}</option>
          </select>
        </label>
      </section>

      <section className="pw-sec">
        <details className="pw-more">
          <summary>{tr("Suggested masks")}</summary>
          <MaskSuggestions photo={id} commits={commits} />
        </details>
        <details
          className="pw-more"
          onToggle={(event) => {
            if (!event.currentTarget.open && state.tool === "points") set({ tool: "brush" });
          }}
        >
          <summary>{tr("Areas without points")}</summary>
          <p>
            {tr(
              "No points are set there when the photos are lined up. Useful for water, clouds and people.",
            )}
          </p>
          <button
            type="button"
            className="pw-btn"
            aria-pressed={state.tool === "points"}
            onClick={() =>
              set(state.tool === "points" ? { tool: "brush" } : { tool: "points", result: false })
            }
          >
            {tr("Draw an area")}
          </button>
          {areas.length > 0 ? (
            <ul className="pw-areas">
              {areas.map((area, index) => (
                <li key={`${area.x} ${area.y} ${area.w} ${area.h} ${index}`}>
                  <span>{tr("{width} × {height} pixels", { width: area.w, height: area.h })}</span>
                  <button
                    type="button"
                    className="pw-link"
                    aria-label={tr("Remove area {number}", { number: index + 1 })}
                    onClick={() =>
                      void commits.run("project_remove_cp_exclusion_rect", {
                        image_id: id,
                        idx: index,
                      })
                    }
                  >
                    {tr("Remove")}
                  </button>
                </li>
              ))}
              {areas.length > 1 ? (
                <li>
                  <button
                    type="button"
                    className="pw-link"
                    onClick={() =>
                      void commits.run("project_clear_cp_exclusion_rects", { image_id: id })
                    }
                  >
                    {tr("Remove all areas")}
                  </button>
                </li>
              ) : null}
            </ul>
          ) : null}
          <label className="pw-tickbox">
            <input
              type="checkbox"
              checked={points?.exclude_from_mask_red === true}
              onChange={(event) =>
                setPoints({ exclude_from_mask_red: event.currentTarget.checked })
              }
            />
            <span>{tr("Also none where the mask hides")}</span>
          </label>
          {points?.exclude_from_mask_red ? (
            <LiveSlider
              label={tr("From a mask strength of")}
              unit=" %"
              value={points.mask_red_threshold / 255}
              min={0}
              max={1}
              step={0.01}
              scale={100}
              onLive={() => {}}
              onCommit={(next) => setPoints({ mask_red_threshold: Math.round(next * 255) })}
            />
          ) : null}
          <label className="pw-stacked">
            <span>{tr("Search for details")}</span>
            <select
              className="pw-select"
              value={points?.sensitivity_preset ?? "default"}
              onChange={(event) => setPoints({ sensitivity_preset: event.currentTarget.value })}
            >
              <option value="default">{tr("Normal")}</option>
              <option value="dark_low_texture">{tr("For dark or smooth photos")}</option>
            </select>
          </label>
        </details>
      </section>
    </>
  );
}
