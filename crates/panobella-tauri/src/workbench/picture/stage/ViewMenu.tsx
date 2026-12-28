/** What the stage shows: lines, notes, hidden photos, and the picture at full
 * resolution. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useTr } from "../../../i18n";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { Segmented } from "../controls/Segmented";
import { Tick } from "../groups/fields";
import { EyeIcon } from "../icons";
import { useViewState } from "./viewState";

export function ViewMenu(props: {
  projectState: ProjectStateResponse;
  /** The picture is drawn by the graphics card. */
  live: boolean;
  commits: EditorCommits;
  onDetail: () => void;
}) {
  const tr = useTr();
  const { commits, projectState } = props;
  const { borders, notes, hidden } = useViewState();
  const [open, setOpen] = React.useState(false);
  const rootRef = React.useRef<HTMLDivElement | null>(null);
  const buttonRef = React.useRef<HTMLButtonElement | null>(null);
  const id = React.useId();
  const { overlays } = projectState.project.editor_ui;
  const fullRange = projectState.editor_preview_mode === "true_hdr";
  const merged = projectState.project.photometric.hdr_workflow === "merge_to_hdr";
  const hiddenHere = projectState.project.images.filter(({ image }) => hidden.has(image.path));

  React.useEffect(() => {
    if (!open) return;
    rootRef.current?.querySelector<HTMLElement>(".pw-viewmenu input")?.focus();
    const outside = (event: Event) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    // Before the keys of the window, where Escape leaves a group.
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopImmediatePropagation();
      setOpen(false);
      buttonRef.current?.focus();
    };
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("keydown", escape, true);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("keydown", escape, true);
    };
  }, [open]);

  return (
    <div ref={rootRef} className="pw-view">
      <button
        ref={buttonRef}
        type="button"
        className="pw-btn"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        data-on={
          borders || notes || hiddenHere.length > 0 || overlays.grid_enabled ? "" : undefined
        }
        onClick={() => setOpen(!open)}
      >
        <EyeIcon />
        {tr("View")}
      </button>
      {open ? (
        <div id={id} className="pw-viewmenu" role="group" aria-label={tr("View")}>
          <Tick
            label={tr("Grid")}
            checked={overlays.grid_enabled}
            onChange={(on) => void commits.overlay("grid_enabled", on)}
          />
          <Tick
            label={tr("Horizon")}
            checked={overlays.horizon_enabled}
            onChange={(on) => void commits.overlay("horizon_enabled", on)}
          />
          <Tick
            label={tr("Borders of the photos")}
            title={tr("Also shows where a photo is missing in a set taken in rows.")}
            checked={borders}
            onChange={(on) => useViewState.setState({ borders: on })}
          />
          <Tick
            label={tr("Notes")}
            title={tr("Notes stay in the project and are never exported.")}
            checked={notes}
            onChange={(on) => {
              useViewState.setState({ notes: on });
              if (on) setOpen(false);
            }}
          />
          {merged || fullRange ? (
            <Segmented
              label={tr("Brightness of the preview")}
              className="pw-wide"
              choices={[
                { value: "display", label: tr("As exported") },
                { value: "hdr", label: tr("Without tone curve") },
              ]}
              value={fullRange ? "hdr" : "display"}
              onChange={(next) => {
                if ((next === "hdr") !== fullRange) void commits.previewMode();
              }}
            />
          ) : null}
          {hiddenHere.length > 0 ? (
            <button
              type="button"
              className="pw-btn"
              onClick={() => useViewState.setState({ hidden: new Set() })}
            >
              {tr("Show hidden photos ({count})", { count: hiddenHere.length })}
            </button>
          ) : null}
          <button
            type="button"
            className="pw-btn"
            onClick={() => {
              setOpen(false);
              props.onDetail();
            }}
          >
            {tr("Detail at full resolution")}
          </button>
          <p>
            {props.live
              ? tr("Drawn by the graphics card.")
              : tr("Drawn without the graphics card, so changes appear later.")}
          </p>
        </div>
      ) : null}
    </div>
  );
}
