import React from "react";
import type { ParallaxSettingsV1 } from "../../../app/types";

type ParallaxConfigSectionProps = {
  parallaxDraft: ParallaxSettingsV1;
  setParallaxDraft: React.Dispatch<React.SetStateAction<ParallaxSettingsV1>>;
};

export function ParallaxConfigSection({
  parallaxDraft,
  setParallaxDraft,
}: ParallaxConfigSectionProps) {
  return (
    <>
      <div className="flex flex-wrap items-center gap-2.5">
        <label className="text-xs text-base-content/70">
          Mode
          <select
            aria-label="parallax-mode"
            className="ml-2"
            value={parallaxDraft.mode}
            onChange={(event) => setParallaxDraft({ ...parallaxDraft, mode: event.target.value })}
          >
            <option value="off">Off</option>
            <option value="planes">Planes</option>
            <option value="auto">Auto (depth hints)</option>
          </select>
        </label>

        <label className="flex items-center gap-1.5 text-xs text-base-content/70">
          <input
            aria-label="parallax-depth-hints-enabled"
            type="checkbox"
            checked={!!parallaxDraft.depth_hints?.enabled}
            onChange={(event) =>
              setParallaxDraft({
                ...parallaxDraft,
                depth_hints: {
                  ...parallaxDraft.depth_hints,
                  enabled: event.target.checked,
                },
              })
            }
          />
          Depth hints
        </label>

        <label className="text-xs text-base-content/70">
          Seam stress weight
          <input
            aria-label="parallax-seam-stress-weight"
            className="ml-2 w-24"
            type="number"
            step="0.05"
            min={0}
            value={Number(parallaxDraft.seam?.parallax_smoothness_weight ?? 0)}
            onChange={(event) =>
              setParallaxDraft({
                ...parallaxDraft,
                seam: {
                  ...parallaxDraft.seam,
                  parallax_smoothness_weight: Math.max(0, Number(event.target.value) || 0),
                },
              })
            }
          />
        </label>
      </div>

      {parallaxDraft.depth_hints?.enabled ? (
        <div className="mt-2.5 flex flex-wrap items-center gap-2.5">
          <label className="text-xs text-base-content/70">
            Hint res scale
            <input
              aria-label="parallax-depth-hints-res-scale"
              className="ml-2 w-24"
              type="number"
              step="0.01"
              min={0.01}
              max={1.0}
              value={Number(parallaxDraft.depth_hints?.res_scale ?? 0.125)}
              onChange={(event) =>
                setParallaxDraft({
                  ...parallaxDraft,
                  depth_hints: {
                    ...parallaxDraft.depth_hints,
                    res_scale: Number(event.target.value),
                  },
                })
              }
            />
          </label>
          <label className="text-xs text-base-content/70">
            Conf min
            <input
              aria-label="parallax-depth-hints-conf-min"
              className="ml-2 w-24"
              type="number"
              step="0.01"
              min={0}
              max={1.0}
              value={Number(parallaxDraft.depth_hints?.conf_min ?? 0.35)}
              onChange={(event) =>
                setParallaxDraft({
                  ...parallaxDraft,
                  depth_hints: {
                    ...parallaxDraft.depth_hints,
                    conf_min: Number(event.target.value),
                  },
                })
              }
            />
          </label>
          <label className="text-xs text-base-content/70">
            Max images
            <input
              aria-label="parallax-depth-hints-max-images"
              className="ml-2 w-24"
              type="number"
              step="1"
              min={2}
              max={16}
              value={Number(parallaxDraft.depth_hints?.max_images ?? 6)}
              onChange={(event) =>
                setParallaxDraft({
                  ...parallaxDraft,
                  depth_hints: {
                    ...parallaxDraft.depth_hints,
                    max_images: Math.max(2, Number(event.target.value) || 2),
                  },
                })
              }
            />
          </label>
        </div>
      ) : null}
    </>
  );
}
