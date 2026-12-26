import React from "react";
import { useTr } from "../../i18n";
import { useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { appInvoke } from "../../runtime";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtNumberField } from "../widgets/PtNumberField";

/**
 * Metadata panel: GPS data — "Use location data
 * of source images" + gray note; Orientation — "Use orientation data of
 * source images" + note; Miscellaneous — Resolution (ppi).
 *
 * The checkboxes back the additive `use_source_gps`/`use_source_orientation`
 * schema flags through `metadata_set_output`: unchecked suppresses the tags
 * at export, checked keeps them. The displayed checked state is
 * `flag !== false` so older projects (flag unset = historical
 * embed-when-present) read as checked, and re-checking clears the flag back
 * to its default instead of pinning `true`.
 *
 * Resolution ppi is informational: the engine never resamples
 * from it. A "find the location" link would map to the output
 * metadata-repair dialog; that wiring misleading in
 * the GPS context, so the empty state now states where GPS tags can actually
 * be embedded instead of offering a clickable dead end.
 */
export function MetadataPanel() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const project = projectState?.project ?? null;
  const metadata = project?.metadata;

  if (!project) {
    return <div className="pt-panel-empty">{tr("No project loaded.")}</div>;
  }

  const useGps = metadata?.use_source_gps !== false;
  const useOrientation = metadata?.use_source_orientation !== false;
  const gps = metadata?.gps ?? null;
  const hasOrientation =
    metadata?.heading_deg != null || metadata?.pitch_deg != null || metadata?.roll_deg != null;

  const commit = async (patch: {
    use_source_gps: boolean | null;
    use_source_orientation: boolean | null;
    resolution_ppi: number | null;
  }) => {
    try {
      const state = await appInvoke<ProjectStateResponse>("metadata_set_output", patch);
      applyProjectState(state);
    } catch {
      // Validation errors keep the previous values (the fields revert).
    }
  };

  const gpsLabel = gps
    ? tr("Location: {lat}, {lon} ({alt}) — embedded in outputs.", {
        lat: gps.lat_deg.toFixed(5),
        lon: gps.lon_deg.toFixed(5),
        alt: gps.alt_m != null ? `${gps.alt_m.toFixed(0)} m` : tr("no altitude"),
      })
    : tr("No location was found in the source images.");

  const orientationLabel = hasOrientation
    ? tr(
        "Orientation from the source images: heading {h}°, pitch {p}°, roll {r}°.",
        {
          h: metadata?.heading_deg != null ? metadata.heading_deg : "—",
          p: metadata?.pitch_deg != null ? metadata.pitch_deg : "—",
          r: metadata?.roll_deg != null ? metadata.roll_deg : "—",
        }
      )
    : tr("No orientation data was found in the source images.");

  return (
    <div className="pt-meta" data-testid="metadata-panel">
      <div className="pt-section-header">
        <h2>{tr("GPS data")}</h2>
      </div>
      <div className="pt-meta-row">
        <div className="pt-meta-label">{tr("Camera location")}</div>
        <div>
          <PtCheckbox
            label={tr("Use location data of source images")}
            checked={useGps}
            onChange={(checked) =>
              void commit({
                use_source_gps: checked ? null : false,
                use_source_orientation: metadata?.use_source_orientation ?? null,
                resolution_ppi: metadata?.resolution_ppi ?? null,
              })
            }
          />
          <div className="pt-meta-note">
            {gpsLabel}
            {!gps ? (
              <span className="pt-meta-note-hint">
                {" "}
                {tr(
                  "GPS tags can be embedded on an export via Tools ▸ AuraStitch ▸ Fix Output Metadata."
                )}
              </span>
            ) : null}
          </div>
        </div>
      </div>
      <div className="pt-meta-row">
        <div className="pt-meta-label">{tr("Orientation:")}</div>
        <div>
          <PtCheckbox
            label={tr("Use orientation data of source images")}
            checked={useOrientation}
            onChange={(checked) =>
              void commit({
                use_source_gps: metadata?.use_source_gps ?? null,
                use_source_orientation: checked ? null : false,
                resolution_ppi: metadata?.resolution_ppi ?? null,
              })
            }
          />
          <div className="pt-meta-note">{orientationLabel}</div>
        </div>
      </div>
      <div className="pt-section-header">
        <h2>{tr("Miscellaneous")}</h2>
      </div>
      <div className="pt-meta-row">
        <div className="pt-meta-label">{tr("Resolution:")}</div>
        <div className="pt-meta-resolution">
          <PtNumberField
            label={undefined}
            value={metadata?.resolution_ppi ?? 300}
            min={1}
            step={1}
            title={tr("Informational output resolution; the engine never resamples from it.")}
            onCommit={(value) =>
              void commit({
                use_source_gps: metadata?.use_source_gps ?? null,
                use_source_orientation: metadata?.use_source_orientation ?? null,
                resolution_ppi: value,
              })
            }
          />
          <span className="pt-meta-unit">ppi</span>
        </div>
      </div>
    </div>
  );
}
