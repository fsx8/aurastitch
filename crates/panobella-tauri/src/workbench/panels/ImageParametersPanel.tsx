import React from "react";
import { useAppStore } from "../../app/store";
import type { PanobellaProjectV1, CameraPoseV1, ProjectStateResponse } from "../../app/types";
import type { ResponseCurveSelectionV1 } from "../../app/types/editor";
import { useTr } from "../../i18n";
import { appInvoke, appPreviewImage, revokePreviewUrl, type PreviewImage } from "../../runtime";
import { yawPitchRollDegFromRotationMatrix } from "../math/euler";

/**
 * Image Parameters panel: the wide
 * per-image table — thumbnails, warped thumbnails on checkerboard, pose
 * angles with full-precision inline editing, read-only EXIF columns,
 * per-image exposure/WB/EV offsets, the disabled Flare column (no flare
 * model exists), and the per-row Camera Curve dropdown.
 *
 * Pose edits go through `project_set_image_pose` (ADR-0006: render state +
 * re-solve seeds, no fingerprint change); photometric columns go through
 * `project_set_image_photometric`. The documented deviation is surfaced
 * inline: with non-empty `fixed_images` the pipeline bypasses the stored
 * solution, so pose edits take effect at the next optimize.
 */

/**
 * Display formatting: ~3 significant digits, trailing zeros
 * trimmed ("-44,7", "1,4", "0,02", "0") — the resting table look.
 */
const REST_FORMAT = new Intl.NumberFormat(undefined, { maximumSignificantDigits: 3 });

/** Full-precision formatting for the inline editor draft. */
const FULL_FORMAT = new Intl.NumberFormat(undefined, { maximumFractionDigits: 12 });

export function formatIpNumber(value: number): string {
  if (!Number.isFinite(value)) return "";
  // The solver can produce -0 (rounds to "-0" through Intl); display it as "0".
  if (Object.is(value, -0)) value = 0;
  return REST_FORMAT.format(value);
}

export function formatIpNumberFull(value: number): string {
  if (!Number.isFinite(value)) return "";
  if (Object.is(value, -0)) value = 0;
  return FULL_FORMAT.format(value);
}

/**
 * Inverse of the display formatting for editor input: a lone comma acts as
 * the decimal separator (comma-locale input, the inline editor's behavior), everything
 * else parses with the standard JS number grammar.
 */
export function parseIpNumber(text: string): number {
  const trimmed = text.trim();
  const normalized = /^[+-]?\d*,\d+$/.test(trimmed) ? trimmed.replace(",", ".") : trimmed;
  return Number(normalized);
}

/** EXIF shutter speed: "1/200" for fractions, "0.5" otherwise. */
export function formatExposureTime(seconds: number | null | undefined): string {
  if (seconds == null || !Number.isFinite(seconds) || seconds <= 0) return "";
  if (seconds >= 1) return formatIpNumber(seconds);
  const denom = Math.round(1 / seconds);
  return `1/${denom}`;
}

/**
 * Blend Priority: relative
 * crossfade share weight, neutral 100; applies while optimum seam finding is
 * OFF. Rounded to an integer and clamped to the
 * backend-accepted 0..=10000 range.
 */
export function normalizeBlendPriority(value: number): number {
  if (!Number.isFinite(value)) return 100;
  return Math.min(10000, Math.max(0, Math.round(value)));
}

/** Uniform RGB gain back to stops for the Exp. offset column. */
export function gainToStops(gain: [number, number, number] | null | undefined): number | null {
  if (!gain) return null;
  const g = gain[0];
  if (!Number.isFinite(g) || g <= 0 || !gain.every((c) => Math.abs(c - g) < 1e-6)) return null;
  return Math.log2(g);
}

/** The pose angles shown in the table, decomposed from the stored matrix. */
export function poseAngles(
  project: PanobellaProjectV1,
  imageId: number,
): { yaw: number; pitch: number; roll: number } | null {
  const pose: CameraPoseV1 | undefined = project.camera_solution?.poses[String(imageId)];
  if (!pose || !Array.isArray(pose.rotation)) return null;
  const [yaw, pitch, roll] = yawPitchRollDegFromRotationMatrix(pose.rotation);
  return { yaw, pitch, roll };
}

/** Per-image camera-curve selection for the dropdown (absent = global). */
export function curveSelectionFor(
  project: PanobellaProjectV1,
  imageId: number,
): ResponseCurveSelectionV1 {
  return project.image_response_curves?.[String(imageId)] ?? "auto";
}

type PoseChannel = "yaw" | "pitch" | "roll";

/** WB column text: compact K/T summary, empty when untouched. */
function formatWbOffset(kelvin: number, tint: number): string {
  const parts: string[] = [];
  if (kelvin !== 0) parts.push(`${formatIpNumber(kelvin)} K`);
  if (tint !== 0) parts.push(`${formatIpNumber(tint)} T`);
  return parts.join(" ");
}

/**
 * Numeric cell with inline editing: double-click opens a full-precision
 * inline editor (the draft is shown verbatim while typing; Enter/blur commit,
 * Escape reverts); the resting display goes through `Intl.NumberFormat`.
 */
function InlineNumberCell(props: {
  value: number | null;
  onCommit: (value: number) => void;
  disabled?: boolean;
  disabledTitle?: string;
  label: string;
}) {
  const [draft, setDraft] = React.useState<string | null>(null);
  if (props.value == null || props.disabled) {
    return (
      <div
        className="pt-ip-cell-text pt-ip-cell-disabled"
        title={props.disabled ? props.disabledTitle : undefined}
      >
        {props.value == null ? "" : formatIpNumber(props.value)}
      </div>
    );
  }
  if (draft !== null) {
    return (
      <input
        type="text"
        inputMode="decimal"
        className="pt-input pt-ip-editor"
        aria-label={props.label}
        autoFocus
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            const parsed = parseIpNumber(draft);
            if (draft.trim().length > 0 && Number.isFinite(parsed)) {
              props.onCommit(parsed);
            }
            setDraft(null);
          } else if (event.key === "Escape") {
            event.preventDefault();
            setDraft(null);
          }
        }}
        onBlur={() => {
          const parsed = parseIpNumber(draft);
          if (draft.trim().length > 0 && Number.isFinite(parsed)) {
            props.onCommit(parsed);
          }
          setDraft(null);
        }}
      />
    );
  }
  const value = props.value;
  return (
    <div
      className="pt-ip-cell-text"
      title={props.label}
      onDoubleClick={(event) => {
        event.stopPropagation();
        setDraft(formatIpNumberFull(value));
      }}
    >
      {formatIpNumber(value)}
    </div>
  );
}

/** Source-image thumbnail with the per-image preview seam. */
function ImageThumbCell(props: { imageId: number; path: string }) {
  const [thumb, setThumb] = React.useState<string | null>(null);
  React.useEffect(() => {
    let cancelled = false;
    let loaded: string | null = null;
    appPreviewImage("load_image_preview_by_id", { image_id: props.imageId, max_dimension: 96 })
      .then((result: PreviewImage) => {
        if (cancelled) {
          revokePreviewUrl(result.url);
          return;
        }
        loaded = result.url;
        setThumb(result.url);
      })
      .catch(() => {
        if (!cancelled) setThumb(null);
      });
    return () => {
      cancelled = true;
      if (loaded) revokePreviewUrl(loaded);
    };
  }, [props.imageId, props.path]);
  return (
    <div className="pt-ip-thumb">
      {thumb ? <img src={thumb} alt={fileNameOf(props.path)} draggable={false} /> : null}
    </div>
  );
}

/**
 * Warped thumbnail (spike outcome (b)): the backend warps the single image by
 * its solved pose. Without a solution the command errors and the documented
 * fallback (c) renders the unwarped thumb on the checkerboard instead.
 * `epoch` bumps after pose edits so the warp is re-fetched.
 */
function WarpedThumbCell(props: {
  imageId: number;
  path: string;
  poseAvailable: boolean;
  epoch: number;
}) {
  const [warp, setWarp] = React.useState<string | null>(null);
  const [failed, setFailed] = React.useState(false);
  const [unwarped, setUnwarped] = React.useState<string | null>(null);

  React.useEffect(() => {
    // Fallback (c) thumb: only needed when the warp is unavailable.
    if (!props.poseAvailable || failed) {
      let cancelled = false;
      let loaded: string | null = null;
      appPreviewImage("load_image_preview_by_id", { image_id: props.imageId, max_dimension: 96 })
        .then((result: PreviewImage) => {
          if (cancelled) {
            revokePreviewUrl(result.url);
            return;
          }
          loaded = result.url;
          setUnwarped(result.url);
        })
        .catch(() => {
          if (!cancelled) setUnwarped(null);
        });
      return () => {
        cancelled = true;
        if (loaded) revokePreviewUrl(loaded);
      };
    }
    return undefined;
  }, [props.imageId, props.poseAvailable, failed, props.path]);

  React.useEffect(() => {
    if (!props.poseAvailable) return;
    let cancelled = false;
    let loaded: string | null = null;
    setFailed(false);
    appPreviewImage("image_render_warped_thumb", { image_id: props.imageId, max_dimension: 96 })
      .then((result: PreviewImage) => {
        if (cancelled) {
          revokePreviewUrl(result.url);
          return;
        }
        loaded = result.url;
        setWarp(result.url);
      })
      .catch(() => {
        if (!cancelled) {
          setWarp(null);
          setFailed(true);
        }
      });
    return () => {
      cancelled = true;
      if (loaded) revokePreviewUrl(loaded);
    };
  }, [props.imageId, props.poseAvailable, props.epoch]);

  return (
    <div
      className="pt-ip-thumb pt-checker pt-ip-warped"
      data-warped={props.poseAvailable && !failed ? "true" : "fallback"}
    >
      <img
        src={props.poseAvailable && !failed ? (warp ?? undefined) : (unwarped ?? undefined)}
        alt=""
        draggable={false}
      />
    </div>
  );
}

function fileNameOf(path: string): string {
  const idx = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return idx >= 0 ? path.slice(idx + 1) : path;
}

export function ImageParametersPanel() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const project = projectState?.project ?? null;
  const [selectedId, setSelectedId] = React.useState<number | null>(null);
  const [warpEpoch, setWarpEpoch] = React.useState<Record<number, number>>({});

  const images = project?.images ?? [];
  const posesAvailable = !!project?.camera_solution;
  const fixedImages = project?.optimize?.fixed_images ?? [];

  if (!project || images.length === 0) {
    return <div className="pt-panel-empty">{tr("No images: add source images first.")}</div>;
  }

  const curveAssets = (project.response_curves ?? []).map((asset) => ({
    id: asset.id,
    name: asset.name,
  }));

  const commitPose = async (imageId: number, channel: PoseChannel, value: number) => {
    const channelArgs =
      channel === "yaw"
        ? { yaw_deg: value }
        : channel === "pitch"
          ? { pitch_deg: value }
          : { roll_deg: value };
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_image_pose", {
        image_id: imageId,
        ...channelArgs,
      });
      applyProjectState(state);
      setWarpEpoch((prev) => ({ ...prev, [imageId]: (prev[imageId] ?? 0) + 1 }));
    } catch {
      // Command errors (no solution yet) surface through the disabled cells.
    }
  };

  const commitPhotometric = async (imageId: number, patch: PhotometricPatch) => {
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_image_photometric", {
        image_ids: [imageId],
        exposure_value: patch.exposure_value ?? null,
        exposure_offset_stops: patch.exposure_offset_stops ?? null,
        kelvin_offset: patch.kelvin_offset ?? null,
        tint_offset: patch.tint_offset ?? null,
        response_curve_mode: patch.response_curve?.mode ?? null,
        response_curve_asset_id: patch.response_curve?.asset_id ?? null,
        blend_priority: patch.blend_priority ?? null,
      });
      applyProjectState(state);
    } catch {
      // Validation errors keep the previous value (the editor reverts).
    }
  };

  const rows = images.map((image, index) => {
    const angles = posesAvailable ? poseAngles(project, image.id) : null;
    const selected = selectedId === image.id || (selectedId === null && index === 0);
    const gainStops = gainToStops(image.exposure_gain_rgb);
    const selection = curveSelectionFor(project, image.id);
    return (
      <tr
        key={image.id}
        className={selected ? "pt-ip-row pt-ip-row-selected" : "pt-ip-row"}
        data-image-id={image.id}
        onClick={() => setSelectedId(image.id)}
      >
        <td className="pt-ip-rownum">{index + 1}</td>
        <td className="pt-ip-cell-thumb">
          <ImageThumbCell imageId={image.id} path={image.image.path} />
        </td>
        <td className="pt-ip-cell-thumb">
          <WarpedThumbCell
            imageId={image.id}
            path={image.image.path}
            poseAvailable={posesAvailable}
            epoch={warpEpoch[image.id] ?? 0}
          />
        </td>
        {(["yaw", "pitch", "roll"] as PoseChannel[]).map((channel) => (
          <td key={channel} className="pt-ip-cell">
            <InlineNumberCell
              label={`${tr(channelLabelKey(channel))} — ${fileNameOf(image.image.path)}`}
              value={angles ? angles[channel] : null}
              disabled={!posesAvailable}
              disabledTitle={tr("Run Align to edit per-image poses.")}
              onCommit={(value) => void commitPose(image.id, channel, value)}
            />
          </td>
        ))}
        <td className="pt-ip-cell">
          <div className="pt-ip-cell-text">{formatExposureTime(image.exif?.exposure_time)}</div>
        </td>
        <td className="pt-ip-cell">
          <div className="pt-ip-cell-text">
            {image.exif?.f_number != null ? formatIpNumber(image.exif.f_number) : ""}
          </div>
        </td>
        <td className="pt-ip-cell">
          <div className="pt-ip-cell-text">
            {image.exif?.iso != null ? String(image.exif.iso) : ""}
          </div>
        </td>
        <td className="pt-ip-cell">
          <InlineNumberCell
            label={`${tr("EV")} — ${fileNameOf(image.image.path)}`}
            value={image.exposure_value ?? 0}
            onCommit={(value) => void commitPhotometric(image.id, { exposure_value: value })}
          />
        </td>
        <td className="pt-ip-cell">
          <InlineNumberCell
            label={`${tr("Exp. offset")} — ${fileNameOf(image.image.path)}`}
            value={gainStops ?? 0}
            onCommit={(value) => void commitPhotometric(image.id, { exposure_offset_stops: value })}
          />
        </td>
        <td className="pt-ip-cell pt-ip-cell-wb">
          <WbCell
            imageId={image.id}
            kelvin={image.wb_kelvin_offset}
            tint={image.wb_tint_offset}
            onCommit={(kelvin, tint) =>
              void commitPhotometric(image.id, { kelvin_offset: kelvin, tint_offset: tint })
            }
          />
        </td>
        <td className="pt-ip-cell">
          <InlineNumberCell
            label={`${tr("Blend Priority")} — ${fileNameOf(image.image.path)}`}
            value={image.blend_priority ?? 100}
            onCommit={(value) =>
              void commitPhotometric(image.id, { blend_priority: normalizeBlendPriority(value) })
            }
          />
        </td>
        <td className="pt-ip-cell">
          <div
            className="pt-ip-cell-text pt-ip-cell-disabled"
            title={tr("Flare correction is not supported yet (disabled).")}
          >
            0
          </div>
        </td>
        <td className="pt-ip-cell pt-ip-cell-curve">
          <select
            className="pt-input pt-ip-curve"
            aria-label={`${tr("Camera Curve")} — ${fileNameOf(image.image.path)}`}
            value={selectionValueKey(selection)}
            onChange={(event) =>
              void commitPhotometric(image.id, {
                response_curve: parseSelectionKey(event.target.value),
              })
            }
          >
            <option value="auto">{tr("Global camera curve")}</option>
            <option value="linear">{tr("Linear")}</option>
            {curveAssets.map((asset) => (
              <option key={asset.id} value={`explicit:${asset.id}`}>
                {asset.name}
              </option>
            ))}
          </select>
        </td>
      </tr>
    );
  });

  return (
    <div className="pt-ip" data-testid="image-parameters-panel">
      <div className="pt-ip-scroll">
        <table className="pt-ip-table">
          <thead>
            <tr>
              <th className="pt-ip-rownum" aria-label="#" />
              <th>{tr("Image")}</th>
              <th>{tr("Warped")}</th>
              <th>
                {tr("Yaw")}
                {fixedImages.length > 0 ? (
                  // The ADR-0006 deviation is explanatory, so it is a
                  // small ⓘ with a hover tooltip beside the affected control.
                  <span
                    className="pt-ip-info"
                    role="img"
                    aria-label={tr(
                      "Fixed images are set: pose edits bypass the stored solution and take effect at the next optimize.",
                    )}
                    title={tr(
                      "Fixed images are set: pose edits bypass the stored solution and take effect at the next optimize.",
                    )}
                  >
                    ⓘ
                  </span>
                ) : null}
              </th>
              <th>{tr("Pitch")}</th>
              <th>{tr("Roll")}</th>
              <th>{tr("Exposure")}</th>
              <th>{tr("Aperture")}</th>
              <th>{tr("ISO")}</th>
              <th>{tr("EV")}</th>
              <th>{tr("Exp. offset")}</th>
              <th>{tr("White balance")}</th>
              <th>
                {tr("Blend Priority")}
                <span
                  className="pt-ip-info"
                  role="img"
                  aria-label={tr(
                    "Relative overlap share weight (neutral 100). Applies while optimum seam finding is off — the higher value gets the larger part of the overlap.",
                  )}
                  title={tr(
                    "Relative overlap share weight (neutral 100). Applies while optimum seam finding is off — the higher value gets the larger part of the overlap.",
                  )}
                >
                  ⓘ
                </span>
              </th>
              <th>{tr("Flare")}</th>
              <th>{tr("Camera Curve")}</th>
            </tr>
          </thead>
          <tbody>{rows}</tbody>
        </table>
      </div>
    </div>
  );
}

type PhotometricPatch = {
  exposure_value?: number;
  exposure_offset_stops?: number;
  kelvin_offset?: number;
  tint_offset?: number;
  blend_priority?: number;
  response_curve?: { mode: string; asset_id?: string };
};

function selectionValueKey(selection: ResponseCurveSelectionV1): string {
  if (selection === "linear") return "linear";
  if (typeof selection === "object" && selection !== null && "explicit" in selection) {
    return `explicit:${selection.explicit.asset_id}`;
  }
  return "auto";
}

function parseSelectionKey(key: string): { mode: string; asset_id?: string } {
  if (key === "linear") return { mode: "linear" };
  if (key.startsWith("explicit:"))
    return { mode: "explicit", asset_id: key.slice("explicit:".length) };
  return { mode: "auto" };
}

/** WB cell: text at rest, stacked kelvin/tint inline editors on double-click. */
function WbCell(props: {
  imageId: number;
  kelvin: number;
  tint: number;
  onCommit: (kelvin: number, tint: number) => void;
}) {
  const [editing, setEditing] = React.useState(false);
  const [kelvinDraft, setKelvinDraft] = React.useState<string | null>(null);
  const [tintDraft, setTintDraft] = React.useState<string | null>(null);

  const commit = () => {
    const kelvin = parseIpNumber(kelvinDraft ?? String(props.kelvin));
    const tint = parseIpNumber(tintDraft ?? String(props.tint));
    if (Number.isFinite(kelvin) && Number.isFinite(tint)) {
      props.onCommit(Math.trunc(kelvin), tint);
    }
    setEditing(false);
    setKelvinDraft(null);
    setTintDraft(null);
  };

  if (!editing) {
    return (
      <div
        className="pt-ip-cell-text"
        title={
          props.kelvin === 0 && props.tint === 0
            ? undefined
            : formatWbOffset(props.kelvin, props.tint)
        }
        onDoubleClick={(event) => {
          event.stopPropagation();
          setKelvinDraft(String(props.kelvin));
          setTintDraft(String(props.tint));
          setEditing(true);
        }}
      >
        {formatWbOffset(props.kelvin, props.tint)}
      </div>
    );
  }
  return (
    <div className="pt-ip-wb-editors" onDoubleClick={(event) => event.stopPropagation()}>
      <input
        type="text"
        inputMode="numeric"
        className="pt-input pt-ip-editor"
        aria-label="Kelvin offset"
        autoFocus
        value={kelvinDraft ?? ""}
        onChange={(event) => setKelvinDraft(event.target.value)}
        onBlur={commit}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            commit();
          } else if (event.key === "Escape") {
            event.preventDefault();
            setEditing(false);
            setKelvinDraft(null);
            setTintDraft(null);
          }
        }}
      />
      <input
        type="text"
        inputMode="decimal"
        className="pt-input pt-ip-editor"
        aria-label="Tint offset"
        value={tintDraft ?? ""}
        onChange={(event) => setTintDraft(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            commit();
          } else if (event.key === "Escape") {
            event.preventDefault();
            setEditing(false);
            setKelvinDraft(null);
            setTintDraft(null);
          }
        }}
        onBlur={commit}
      />
    </div>
  );
}

function channelLabelKey(channel: PoseChannel): string {
  return channel === "yaw" ? "Yaw" : channel === "pitch" ? "Pitch" : "Roll";
}
