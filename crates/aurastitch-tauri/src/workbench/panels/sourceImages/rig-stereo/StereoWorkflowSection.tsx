import React from "react";
import type { ProjectRigV1, StereoSettingsV1 } from "../../../../app/types";
import { cn } from "../../../../lib/ui";
import type { StereoConfigWarning } from "./utils";

type StereoWorkflowSectionProps = {
  currentRig: ProjectRigV1 | null;
  stereoValue: StereoSettingsV1;
  stereoWarning: StereoConfigWarning | null;
  setStereoDraft: React.Dispatch<React.SetStateAction<StereoSettingsV1 | null>>;
  onApply: () => void;
  onClear: () => void;
};

export function StereoWorkflowSection({
  currentRig,
  stereoValue,
  stereoWarning,
  setStereoDraft,
  onApply,
  onClear,
}: StereoWorkflowSectionProps) {
  return (
    <div className="rounded-box border-base-300 bg-base-100 mt-3 border p-3">
      <div className="text-base-content/80 text-xs font-extrabold">Stereo workflow</div>
      <div className="text-base-content/60 mt-1 text-xs">
        Configure left/right rendering from the rig with comfortable defaults. These settings stay
        with the project and templates.
      </div>
      <label className="text-base-content/70 mt-2.5 flex items-center gap-2 text-xs">
        <input
          aria-label="stereo-enabled"
          type="checkbox"
          checked={!!stereoValue.enabled}
          onChange={(e) => setStereoDraft({ ...stereoValue, enabled: e.target.checked })}
        />
        Enable stereo workflow
      </label>

      <div className="mt-2.5 grid gap-2.5 md:grid-cols-2 xl:grid-cols-4">
        <label className="text-base-content/70 text-xs">
          Baseline / IPD (mm)
          <input
            aria-label="stereo-baseline-mm"
            type="number"
            min="1"
            step="1"
            className="input input-bordered mt-1 w-full"
            value={
              Number.isFinite(stereoValue.baseline_m)
                ? Number((stereoValue.baseline_m * 1000).toFixed(1))
                : ""
            }
            onChange={(e) =>
              setStereoDraft({ ...stereoValue, baseline_m: Number(e.target.value) / 1000 })
            }
          />
        </label>
        <label className="text-base-content/70 text-xs">
          Left slot
          <select
            aria-label="stereo-left-slot"
            className="select select-bordered mt-1 w-full"
            value={stereoValue.left_slot_id}
            onChange={(e) => setStereoDraft({ ...stereoValue, left_slot_id: e.target.value })}
          >
            {(currentRig?.slots ?? []).length === 0 ? (
              <option value="">(no rig slots)</option>
            ) : null}
            {(currentRig?.slots ?? []).map((slot) => (
              <option key={slot.id} value={slot.id}>
                {slot.id}
              </option>
            ))}
          </select>
        </label>
        <label className="text-base-content/70 text-xs">
          Right slot
          <select
            aria-label="stereo-right-slot"
            className="select select-bordered mt-1 w-full"
            value={stereoValue.right_slot_id}
            onChange={(e) => setStereoDraft({ ...stereoValue, right_slot_id: e.target.value })}
          >
            {(currentRig?.slots ?? []).length === 0 ? (
              <option value="">(no rig slots)</option>
            ) : null}
            {(currentRig?.slots ?? []).map((slot) => (
              <option key={slot.id} value={slot.id}>
                {slot.id}
              </option>
            ))}
          </select>
        </label>
        <label className="text-base-content/70 text-xs">
          Convergence
          <select
            aria-label="stereo-convergence-mode"
            className="select select-bordered mt-1 w-full"
            value={stereoValue.convergence?.mode ?? "parallel"}
            onChange={(e) =>
              setStereoDraft({
                ...stereoValue,
                convergence: {
                  ...stereoValue.convergence,
                  mode: e.target.value,
                  distance_m:
                    e.target.value === "parallel"
                      ? null
                      : (stereoValue.convergence?.distance_m ?? 4),
                  yaw_offset_deg:
                    e.target.value === "parallel"
                      ? null
                      : (stereoValue.convergence?.yaw_offset_deg ?? null),
                },
              })
            }
          >
            <option value="parallel">Parallel</option>
            <option value="toe_in">Toe-in</option>
          </select>
        </label>
      </div>

      {(stereoValue.convergence?.mode ?? "parallel") === "toe_in" ? (
        <div className="mt-2.5 grid gap-2.5 md:grid-cols-2 xl:grid-cols-4">
          <label className="text-base-content/70 text-xs">
            Convergence distance (m)
            <input
              aria-label="stereo-convergence-distance"
              type="number"
              min="0"
              step="0.1"
              className="input input-bordered mt-1 w-full"
              value={stereoValue.convergence?.distance_m ?? ""}
              onChange={(e) => {
                const raw = e.target.value.trim();
                setStereoDraft({
                  ...stereoValue,
                  convergence: {
                    ...stereoValue.convergence,
                    distance_m: raw === "" ? null : Number(raw),
                  },
                });
              }}
            />
          </label>
          <label className="text-base-content/70 text-xs">
            Yaw offset per eye (deg, optional)
            <input
              aria-label="stereo-yaw-offset"
              type="number"
              min="0"
              step="0.1"
              className="input input-bordered mt-1 w-full"
              value={stereoValue.convergence?.yaw_offset_deg ?? ""}
              onChange={(e) => {
                const raw = e.target.value.trim();
                setStereoDraft({
                  ...stereoValue,
                  convergence: {
                    ...stereoValue.convergence,
                    yaw_offset_deg: raw === "" ? null : Number(raw),
                  },
                });
              }}
            />
          </label>
        </div>
      ) : null}

      <label className="text-base-content/70 mt-2.5 flex items-center gap-2 text-xs">
        <input
          aria-label="stereo-lock-seams"
          type="checkbox"
          checked={!!stereoValue.lock_seams_across_eyes}
          onChange={(e) =>
            setStereoDraft({ ...stereoValue, lock_seams_across_eyes: e.target.checked })
          }
        />
        Lock seams across eyes
      </label>

      {stereoWarning ? (
        <div
          className={cn(
            "mt-2.5 rounded-box border px-3 py-2 text-xs",
            stereoWarning.level === "error"
              ? "border-error/30 bg-error/10 text-error"
              : stereoWarning.level === "warning"
                ? "border-warning/40 bg-warning/10 text-warning"
                : "border-info/30 bg-info/10 text-info",
          )}
        >
          {stereoWarning.message}
        </div>
      ) : null}

      <div className="mt-2.5 flex flex-wrap gap-2">
        <button className="btn btn-sm" onClick={onApply}>
          Apply stereo settings
        </button>
        <button className="btn btn-sm" onClick={onClear}>
          Clear stereo
        </button>
      </div>
    </div>
  );
}
