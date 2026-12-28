/**
 * Detail Viewer "View" sidebar section: the
 * yaw/pitch/diagonal-FoV virtual camera driving the window's rectilinear view
 * of 360°×180° (equirectangular) outputs. Accordion header + rows mirror the
 * PE sidebar sections (`PeSections.tsx` markup, shared `.pe-section` CSS).
 *
 * View-local state only (like the PE's display exposure): changes dispatch to
 * the window through `onViewChange` and never write project state. The pitch
 * row's ○ button (reset) restores yaw 0 / pitch 0 / FoV 50°.
 *
 * For planar/limited outputs (`spherical === false`) the controls render
 * disabled with the "available for 360° panoramas" tooltip; the window keeps
 * its pixel-zoom sample view in that case.
 */

import React from "react";
import { useTr } from "../../i18n";
import { cn } from "../../lib/ui";
import { PtButton } from "../widgets/PtButton";
import { PtNumberField } from "../widgets/PtNumberField";
import {
  clampPitchDeg,
  DV_FOV_MAX,
  DV_FOV_MIN,
  DV_YAW_MAX,
  DV_YAW_MIN,
  DV_DEFAULT_VIEW,
  normalizeDvView,
  wrapYawDeg,
  type DvViewState,
} from "./viewMath";

export function ViewSection(props: {
  expanded: boolean;
  onToggleExpanded: () => void;
  view: DvViewState;
  onViewChange: (next: DvViewState) => void;
  /** True when the project output is spherical/equirectangular (360°×180°). */
  spherical: boolean;
}) {
  const tr = useTr();
  const disabled = !props.spherical;
  const disabledTitle = tr("Available for 360° panoramas");

  const patch = (updates: Partial<DvViewState>) => {
    props.onViewChange(normalizeDvView({ ...props.view, ...updates }));
  };

  // Keyboard nudges while the section body itself is focused (ArrowLeft/
  // Right yaw, ArrowUp/Down pitch; Shift = 10°). Inputs keep their own
  // editing behavior — the handler only acts on the group element.
  const onBodyKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.target !== event.currentTarget || disabled) return;
    const step = event.shiftKey ? 10 : 1;
    switch (event.key) {
      case "ArrowLeft":
        event.preventDefault();
        patch({ yawDeg: wrapYawDeg(props.view.yawDeg + step) });
        return;
      case "ArrowRight":
        event.preventDefault();
        patch({ yawDeg: wrapYawDeg(props.view.yawDeg - step) });
        return;
      case "ArrowUp":
        event.preventDefault();
        patch({ pitchDeg: clampPitchDeg(props.view.pitchDeg + step) });
        return;
      case "ArrowDown":
        event.preventDefault();
        patch({ pitchDeg: clampPitchDeg(props.view.pitchDeg - step) });
    }
  };

  return (
    <div className="pe-section" data-testid="dv-section-view">
      <button
        type="button"
        className={cn("pe-section-header", props.expanded && "pe-section-header-active")}
        aria-expanded={props.expanded}
        data-testid="dv-section-view-header"
        onClick={props.onToggleExpanded}
      >
        <span className="pe-section-caret">{props.expanded ? "▾" : "▸"}</span>
        {tr("View")}
      </button>
      {props.expanded ? (
        <div
          className="pe-section-body"
          data-testid="dv-view-body"
          role="group"
          aria-label={tr("Virtual camera view")}
          tabIndex={disabled ? -1 : 0}
          title={disabled ? disabledTitle : undefined}
          onKeyDown={onBodyKeyDown}
        >
          <div className="pe-field-row">
            <span className="pe-field-label">{tr("Yaw:")}</span>
            <PtNumberField
              value={props.view.yawDeg}
              min={DV_YAW_MIN}
              max={DV_YAW_MAX}
              step={1}
              disabled={disabled}
              ariaLabel={tr("Yaw")}
              title={disabled ? disabledTitle : undefined}
              onCommit={(value) => patch({ yawDeg: value })}
            />
          </div>
          <div className="pe-field-row">
            <span className="pe-field-label">{tr("Pitch:")}</span>
            <PtNumberField
              value={props.view.pitchDeg}
              min={-90}
              max={90}
              step={1}
              disabled={disabled}
              ariaLabel={tr("Pitch")}
              title={disabled ? disabledTitle : undefined}
              onCommit={(value) => patch({ pitchDeg: value })}
            />
            <PtButton
              title={disabled ? disabledTitle : tr("Nudge pitch down")}
              disabled={disabled}
              onClick={() => patch({ pitchDeg: clampPitchDeg(props.view.pitchDeg - 1) })}
            >
              ↓
            </PtButton>
            <PtButton
              title={disabled ? disabledTitle : tr("Reset view")}
              disabled={disabled}
              onClick={() => props.onViewChange({ ...DV_DEFAULT_VIEW })}
            >
              ○
            </PtButton>
            <PtButton
              title={disabled ? disabledTitle : tr("Nudge pitch up")}
              disabled={disabled}
              onClick={() => patch({ pitchDeg: clampPitchDeg(props.view.pitchDeg + 1) })}
            >
              ↑
            </PtButton>
          </div>
          <div className="pe-field-row">
            <span className="pe-field-label">{tr("Field of view:")}</span>
            <PtNumberField
              value={props.view.fovDeg}
              min={DV_FOV_MIN}
              max={DV_FOV_MAX}
              step={1}
              disabled={disabled}
              ariaLabel={tr("Field of view")}
              title={disabled ? disabledTitle : undefined}
              onCommit={(value) => patch({ fovDeg: value })}
            />
            <span className="pe-field-label">{tr("(diagonal)")}</span>
          </div>
          <div className="pe-disclosure">
            {disabled
              ? tr("Available for 360° panoramas")
              : tr("Rectilinear sampling of the stitched preview; view-local only.")}
          </div>
        </div>
      ) : null}
    </div>
  );
}
