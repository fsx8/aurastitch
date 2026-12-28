import React from "react";
import type { PanobellaProjectV1, ExclusionRectV1, ProjectStateResponse } from "../../../app/types";
import { fileName } from "../../../lib/tabShared";
import { useCoalescedSlider } from "../useCoalescedSlider";

export function MaskingControls(props: {
  images: ProjectStateResponse["project"]["images"];
  selectedId: number | null;
  setSelectedId: (value: number | null) => void;
  brushSize: number;
  setBrushSize: (value: number) => void;
  brushHardness: number;
  setBrushHardness: (value: number) => void;
  brushChannel: 0 | 1;
  setBrushChannel: (value: 0 | 1) => void;
  brushValue: number;
  setBrushValue: (value: number) => void;
  maskOpacity: number;
  setMaskOpacity: (value: number) => void;
  controlPointAssistant: PanobellaProjectV1["control_point_assistant"];
  selectedImage: ProjectStateResponse["project"]["images"][number] | null;
  exclusionRects: ExclusionRectV1[];
  onSetControlPointAssistant: (patch: {
    exclude_from_mask_red: boolean | null;
    mask_red_threshold: number | null;
    sensitivity_preset: string | null;
  }) => Promise<void>;
  onClearRects: () => Promise<void>;
  onRemoveRect: (index: number) => Promise<void>;
  onClearMask: () => Promise<void>;
  onInvertExclude: () => Promise<void>;
}) {
  // One drag = one backend commit. The
  // CP threshold writes `project_set_control_point_assistant` on every input
  // tick otherwise — a 0..255 drag would push up to 255 undo entries into
  // the 50-entry history. Errors are surfaced by the section's own handler.
  const cpThresholdSlider = useCoalescedSlider({
    value: props.controlPointAssistant?.mask_red_threshold ?? 128,
    commit: async (value) => {
      await props.onSetControlPointAssistant({
        exclude_from_mask_red: null,
        mask_red_threshold: value,
        sensitivity_preset: null,
      });
      return true;
    },
  });

  return (
    <>
      <div className="mb-3 flex flex-wrap items-end gap-3">
        <label className="form-control">
          <span className="label-text text-base-content/70 text-xs">Select Image</span>
          <select
            className="select select-bordered mt-1"
            value={props.selectedId ?? ""}
            onChange={(event) => props.setSelectedId(Number(event.target.value))}
          >
            {props.images.map((image) => (
              <option key={image.id} value={image.id}>
                {image.id}: {fileName(image.image.path)}
              </option>
            ))}
          </select>
        </label>

        <div className="flex flex-wrap gap-2">
          <button
            className={props.brushChannel === 0 ? "btn btn-error btn-sm" : "btn btn-outline btn-sm"}
            onClick={() => {
              props.setBrushChannel(0);
              props.setBrushValue(255);
            }}
          >
            Exclude (Red)
          </button>
          <button
            className={
              props.brushChannel === 1 ? "btn btn-success btn-sm" : "btn btn-outline btn-sm"
            }
            onClick={() => {
              props.setBrushChannel(1);
              props.setBrushValue(255);
            }}
          >
            Include (Green)
          </button>
          <button className="btn btn-sm" onClick={() => props.setBrushValue(0)}>
            Eraser
          </button>
        </div>

        <label className="text-base-content/70 flex items-center gap-2 text-xs">
          <span>Size</span>
          <input
            type="range"
            className="range range-primary range-sm w-28"
            min="1"
            max="200"
            value={props.brushSize}
            onChange={(event) => props.setBrushSize(Number(event.target.value))}
          />
          <span>{props.brushSize}</span>
        </label>
        <label className="text-base-content/70 flex items-center gap-2 text-xs">
          <span>Hardness</span>
          <input
            type="range"
            className="range range-primary range-sm w-28"
            min="0"
            max="1"
            step="0.01"
            value={props.brushHardness}
            onChange={(event) => props.setBrushHardness(Number(event.target.value))}
          />
        </label>
        <label className="text-base-content/70 flex items-center gap-2 text-xs">
          <span>Overlay Opacity</span>
          <input
            type="range"
            className="range range-primary range-sm w-28"
            min="0"
            max="1"
            step="0.01"
            value={props.maskOpacity}
            onChange={(event) => props.setMaskOpacity(Number(event.target.value))}
          />
        </label>

        <div className="flex flex-wrap items-center gap-3">
          <label className="label cursor-pointer gap-2">
            <input
              type="checkbox"
              className="checkbox checkbox-sm"
              checked={!!props.controlPointAssistant?.exclude_from_mask_red}
              onChange={(event) =>
                void props.onSetControlPointAssistant({
                  exclude_from_mask_red: event.target.checked,
                  mask_red_threshold: null,
                  sensitivity_preset: null,
                })
              }
            />
            <span className="label-text text-base-content/70 text-xs">Exclude CPs in Red</span>
          </label>

          <label className="text-base-content/70 flex items-center gap-2 text-xs">
            <span>CP Red Threshold</span>
            <input
              type="range"
              className="range range-warning range-sm w-28"
              min="0"
              max="255"
              {...cpThresholdSlider.sliderProps}
            />
            <span>
              {cpThresholdSlider.draft ?? props.controlPointAssistant?.mask_red_threshold ?? 128}
            </span>
          </label>

          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">CP Sensitivity</span>
            <select
              className="select select-bordered select-sm mt-1"
              value={props.controlPointAssistant?.sensitivity_preset ?? "default"}
              onChange={(event) =>
                void props.onSetControlPointAssistant({
                  exclude_from_mask_red: null,
                  mask_red_threshold: null,
                  sensitivity_preset: event.target.value,
                })
              }
            >
              <option value="default">Default</option>
              <option value="dark_low_texture">Dark / Low texture</option>
            </select>
          </label>

          <div className="flex flex-wrap items-center gap-2">
            <span className="text-base-content/60 text-xs">
              CP exclusion rects: {props.exclusionRects.length}. Hold Shift and drag on the image to
              add.
            </span>
            <button
              className="btn btn-sm"
              disabled={!props.selectedImage || props.exclusionRects.length === 0}
              onClick={() => void props.onClearRects()}
            >
              Clear rects
            </button>
          </div>
        </div>
      </div>

      {props.selectedImage && props.exclusionRects.length > 0 ? (
        <div className="rounded-box border-base-300 bg-base-100 mb-3 border p-3 shadow-sm">
          <div className="text-base-content mb-2 text-sm font-semibold">CP Exclusion Rects</div>
          <div className="flex flex-col gap-2">
            {props.exclusionRects.map((rect, index) => (
              <div key={index} className="flex items-center justify-between gap-2">
                <div className="text-base-content/70 truncate font-mono text-xs">
                  #{index} x={rect.x} y={rect.y} w={rect.w} h={rect.h}
                </div>
                <button className="btn btn-xs" onClick={() => void props.onRemoveRect(index)}>
                  Remove
                </button>
              </div>
            ))}
          </div>
        </div>
      ) : null}

      <div className="mb-3 flex flex-wrap gap-2">
        <button
          className="btn btn-sm"
          disabled={props.selectedId === null}
          onClick={() => void props.onClearMask()}
        >
          Clear mask
        </button>
        <button
          className="btn btn-sm"
          disabled={props.selectedId === null}
          onClick={() => void props.onInvertExclude()}
        >
          Invert Exclude
        </button>
      </div>
    </>
  );
}
