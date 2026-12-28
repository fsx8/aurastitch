import React from "react";
import type { ParallaxSettingsV1, PlaneAxis } from "../../../app/types";
import {
  appendPlane,
  appendPlaneRegion,
  buildPresetRegion,
  removePlane,
  removePlaneRegion,
  updatePlane,
} from "./parallax";

type ParallaxPlanesSectionProps = {
  parallaxDraft: ParallaxSettingsV1;
  setParallaxDraft: React.Dispatch<React.SetStateAction<ParallaxSettingsV1>>;
  onOpenRectDialog: (planeIndex: number) => void;
  onSave: () => void;
};

export function ParallaxPlanesSection({
  parallaxDraft,
  setParallaxDraft,
  onOpenRectDialog,
  onSave,
}: ParallaxPlanesSectionProps) {
  return (
    <>
      <div className="mt-3">
        <div className="flex items-center gap-2">
          <div className="text-xs font-semibold">Planes</div>
          <button
            aria-label="parallax-add-plane"
            onClick={() => {
              setParallaxDraft(appendPlane(parallaxDraft));
            }}
          >
            Add plane
          </button>
          <button
            aria-label="parallax-clear-planes"
            onClick={() => setParallaxDraft({ ...parallaxDraft, planes: [] })}
            disabled={(parallaxDraft.planes?.length ?? 0) === 0}
          >
            Clear
          </button>
        </div>

        <div className="mt-2 flex flex-col gap-2">
          {(parallaxDraft.planes ?? []).length === 0 ? (
            <div className="text-base-content/50 text-xs">(no planes)</div>
          ) : (
            (parallaxDraft.planes ?? []).map((plane, planeIndex) => (
              <div key={planeIndex} className="rounded-box border-base-300 border p-2">
                <div className="flex flex-wrap items-center gap-2.5">
                  <label className="text-base-content/70 text-xs">
                    Axis
                    <select
                      aria-label={`parallax-plane-axis-${planeIndex}`}
                      className="ml-2"
                      value={plane.axis}
                      onChange={(event) => {
                        setParallaxDraft(
                          updatePlane(parallaxDraft, planeIndex, (currentPlane) => ({
                            ...currentPlane,
                            axis: event.target.value as PlaneAxis,
                          })),
                        );
                      }}
                    >
                      <option value="x">X</option>
                      <option value="y">Y</option>
                      <option value="z">Z</option>
                    </select>
                  </label>
                  <label className="text-base-content/70 text-xs">
                    Priority
                    <input
                      aria-label={`parallax-plane-priority-${planeIndex}`}
                      className="ml-2 w-20"
                      type="number"
                      step="1"
                      value={Number(plane.priority ?? 0)}
                      onChange={(event) => {
                        setParallaxDraft(
                          updatePlane(parallaxDraft, planeIndex, (currentPlane) => ({
                            ...currentPlane,
                            priority: Number(event.target.value) || 0,
                          })),
                        );
                      }}
                    />
                  </label>
                  <button
                    aria-label={`parallax-plane-delete-${planeIndex}`}
                    onClick={() => {
                      setParallaxDraft(removePlane(parallaxDraft, planeIndex));
                    }}
                  >
                    Delete
                  </button>
                </div>

                <div className="mt-2 flex flex-wrap gap-2">
                  <button
                    aria-label={`parallax-plane-add-full-${planeIndex}`}
                    onClick={() => {
                      setParallaxDraft(
                        appendPlaneRegion(parallaxDraft, planeIndex, buildPresetRegion("full")),
                      );
                    }}
                  >
                    Add full-frame region
                  </button>
                  <button
                    aria-label={`parallax-plane-add-center-${planeIndex}`}
                    onClick={() => {
                      setParallaxDraft(
                        appendPlaneRegion(parallaxDraft, planeIndex, buildPresetRegion("center")),
                      );
                    }}
                  >
                    Add center region
                  </button>
                  <button
                    aria-label={`parallax-plane-add-rect-${planeIndex}`}
                    onClick={() => {
                      onOpenRectDialog(planeIndex);
                    }}
                  >
                    Add custom rect...
                  </button>
                </div>

                <div className="text-base-content/60 mt-2 text-xs">
                  Regions: {(plane.regions ?? []).length}
                </div>
                {(plane.regions ?? []).length > 0 ? (
                  <div className="mt-1.5 flex flex-col gap-1.5">
                    {(plane.regions ?? []).map((region, regionIndex) => (
                      <div key={regionIndex} className="flex items-center gap-2">
                        <div className="text-base-content/70 flex-1 font-mono text-[11px]">
                          poly[{region.polygon_uv.length}]
                        </div>
                        <button
                          aria-label={`parallax-plane-region-delete-${planeIndex}-${regionIndex}`}
                          onClick={() => {
                            setParallaxDraft(
                              removePlaneRegion(parallaxDraft, planeIndex, regionIndex),
                            );
                          }}
                        >
                          Delete
                        </button>
                      </div>
                    ))}
                  </div>
                ) : null}
              </div>
            ))
          )}
        </div>
      </div>

      <div className="mt-2.5">
        <button aria-label="parallax-save" onClick={onSave}>
          Save parallax settings
        </button>
      </div>
    </>
  );
}
