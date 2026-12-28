/** Exposure, warmth and position of the selected photos. A slider shows the
 * mean of several photos and changes all of them by the same amount. */

import React from "react";
import type { PanobellaProjectV1 } from "../../../app/types";
import { useTr } from "../../../i18n";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import type { PeEngine, PhotoAngles } from "../../renderer/PeEngine";
import { LiveSlider } from "../controls/LiveSlider";
import { exposureStops, gainsAfter, kelvinOf, warmthOf, whiteBalanceFactors } from "./photoLight";

type Rgb = [number, number, number];
type Photo = PanobellaProjectV1["images"][number];

const mean = (values: number[]) =>
  values.reduce((sum, value) => sum + value, 0) / Math.max(1, values.length);

export function LightSliders(props: {
  project: PanobellaProjectV1;
  photos: Photo[];
  engine: PeEngine | null;
  commits: EditorCommits;
}) {
  const tr = useTr();
  const { project, photos, engine, commits } = props;
  const balance = React.useMemo(() => whiteBalanceFactors(project), [project]);
  /** Until the engine has answered, what the project says. */
  const gainOf = (photo: Photo): Rgb => {
    const found = engine?.storedGain(photo.id);
    if (found) return found;
    const wb = balance.get(photo.id) ?? [1, 1, 1];
    const own = photo.exposure_gain_rgb ?? [1, 1, 1];
    return [own[0] * wb[0], own[1] * wb[1], own[2] * wb[2]];
  };
  // A string, so that a live step that changes none of it renders nothing.
  const stored = React.useSyncExternalStore(
    React.useCallback((listener) => engine?.subscribeLive(listener) ?? (() => {}), [engine]),
    () => photos.map((photo) => gainOf(photo).join()).join(";"),
  );
  const stops = stored
    .split(";")
    .map((gain, index) =>
      exposureStops(
        gain.split(",").map(Number) as Rgb,
        balance.get(photos[index]?.id) ?? [1, 1, 1],
      ),
    );
  const exposure = mean(stops);
  const warmth = mean(photos.map((photo) => warmthOf(photo.wb_kelvin_offset ?? 0)));
  const byHand = photos.some(
    (photo) => photo.exposure_gain_rgb || photo.wb_kelvin_offset || photo.wb_tint_offset,
  );

  /** Offsets of the selected photos for a new mean. */
  const kelvins = (next: number) =>
    new Map(
      photos.map((photo) => [
        photo.id,
        kelvinOf(warmthOf(photo.wb_kelvin_offset ?? 0) + next - warmth),
      ]),
    );
  const exposures = (next: number) =>
    new Map(photos.map((photo, index) => [photo.id, stops[index] + next - exposure]));
  const show = (after: Map<number, Rgb>, wanted?: Map<number, number>) => {
    if (!engine) return;
    const now = new Map(project.images.map((photo) => [photo.id, gainOf(photo)]));
    engine.setLive({ gains: gainsAfter(now, balance, after, wanted) });
  };
  const store = (field: string, values: Map<number, number>) => {
    const save = () =>
      commits.batch(
        [...values].map(([id, value]) => [
          "project_set_image_photometric",
          { image_ids: [id], [field]: value },
        ]),
      );
    void (engine ? engine.commitLive(save) : save());
  };

  return (
    <>
      <LiveSlider
        label={tr("Exposure")}
        unit=" EV"
        value={exposure}
        min={-2}
        max={2}
        numberMin={-8}
        numberMax={8}
        step={0.1}
        onHold={(held) => engine?.holdFit(held)}
        onLive={(value) => show(balance, exposures(value))}
        onCommit={(value) => store("exposure_offset_stops", exposures(value))}
      />
      <LiveSlider
        label={tr("Warmth")}
        unit=""
        value={warmth}
        min={-50}
        max={50}
        numberMin={-90}
        numberMax={90}
        step={1}
        onHold={(held) => engine?.holdFit(held)}
        onLive={(value) => show(whiteBalanceFactors(project, kelvins(value)))}
        onCommit={(value) => store("kelvin_offset", kelvins(value))}
      />
      {byHand ? (
        <div>
          <button
            type="button"
            className="pw-link"
            title={tr("The light of these photos is matched to the others again")}
            onClick={() =>
              void commits.run("project_set_image_photometric", {
                image_ids: photos.map((photo) => photo.id),
                exposure_automatic: true,
                kelvin_offset: 0,
                tint_offset: 0,
              })
            }
          >
            {tr("Back to automatic")}
          </button>
        </div>
      ) : null}
    </>
  );
}

export function PositionSliders(props: {
  photos: Photo[];
  engine: PeEngine | null;
  angles: ReadonlyMap<number, PhotoAngles>;
}) {
  const tr = useTr();
  const { photos, engine, angles } = props;
  const ids = photos.map((photo) => photo.id);
  const first = ids[0];
  const slider = (axis: 0 | 1 | 2, label: string, title: string, limit: number) => (
    <div title={title}>
      <LiveSlider
        label={label}
        unit="°"
        value={angles.get(first)?.[axis] ?? 0}
        min={-limit}
        max={limit}
        step={0.1}
        disabled={!engine}
        onHold={(held) => engine?.holdFit(held)}
        onLive={(value) => {
          if (!engine) return;
          const by = value - (engine.photoAngles(first)?.[axis] ?? value);
          const next = new Map<number, PhotoAngles>();
          for (const id of ids) {
            const now = engine.photoAngles(id);
            if (!now) continue;
            const turned: PhotoAngles = [...now];
            turned[axis] += by;
            next.set(id, turned);
          }
          engine.setLive({ photos: next });
        }}
        onCommit={() => engine?.commitPhotos()}
        follow={(show) =>
          engine?.subscribeLive(() => {
            const now = engine.photoAngles(first);
            if (now) show(now[axis]);
          }) ?? (() => {})
        }
      />
    </div>
  );
  return (
    <>
      {slider(0, tr("Turn"), tr("To the left and right (yaw)"), 180)}
      {slider(1, tr("Up and down"), tr("Up and down (pitch)"), 90)}
      {slider(2, tr("Rotate"), tr("Around its middle (roll)"), 180)}
    </>
  );
}
