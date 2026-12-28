/** Brightness and warmth of single photos, computed as the engine does, so that
 * a slider shows its effect before the engine has rendered anything. */

import type { PanobellaProjectV1 } from "../../../app/types";
import { kelvinToRgbGains } from "../../panoramaEditor/photometricPreview";

type Rgb = [number, number, number];

/** One step of warmth in kelvin. A higher temperature gives a cooler picture,
 * so warmth counts the other way. */
export const WARMTH_KELVIN = 50;
export const warmthOf = (kelvinOffset: number): number => -kelvinOffset / WARMTH_KELVIN || 0;
export const kelvinOf = (warmth: number): number => Math.round(-warmth * WARMTH_KELVIN) || 0;

const REFERENCE_KELVIN = 5500;

/** What the white balance does to each photo (`white_balance_gain_factors` in
 * the engine). `offsets` replaces the stored kelvin offsets of some photos. */
export function whiteBalanceFactors(
  project: PanobellaProjectV1,
  offsets?: ReadonlyMap<number, number>,
): Map<number, Rgb> {
  const { wb_kelvin: kelvin, wb_tint: tint } = project.photometric;
  const asShot = kelvin === 0;
  const start = asShot ? REFERENCE_KELVIN : kelvin;
  const own = project.images.map((image) => ({
    id: image.id,
    group: image.wb_group_id || null,
    kelvin: clamp(start + (offsets?.get(image.id) ?? image.wb_kelvin_offset ?? 0), 1000, 40000),
    tint: clamp(tint + (image.wb_tint_offset ?? 0), -1, 1),
  }));
  const reference = kelvinToRgbGains(REFERENCE_KELVIN, 0);
  return new Map(
    own.map((image) => {
      const like = image.group ? own.filter((other) => other.group === image.group) : [image];
      const mean = (pick: (one: (typeof own)[number]) => number) =>
        like.reduce((sum, one) => sum + pick(one), 0) / like.length;
      const gains = kelvinToRgbGains(
        Math.round(mean((one) => one.kelvin)),
        mean((one) => one.tint),
      );
      if (!asShot) return [image.id, gains];
      const relative = gains.map((gain, channel) => gain / reference[channel]);
      const peak = Math.max(...relative);
      return [image.id, relative.map((gain) => gain / peak) as Rgb];
    }),
  );
}

/** How much brighter than taken a photo is shown, in stops, without its white
 * balance. `gain` is what the stage uses for it. */
export function exposureStops(gain: Rgb, whiteBalance: Rgb): number {
  const own = gain.map((value, channel) => value / (whiteBalance[channel] || 1));
  const mean = (own[0] + own[1] + own[2]) / 3;
  return mean > 0 ? Math.log2(mean) : 0;
}

/** The gains of all photos after some of them changed. A photo that gets a new
 * exposure loses the gain per channel that the engine may have found for it,
 * as it does in the engine. */
export function gainsAfter(
  now: ReadonlyMap<number, Rgb>,
  before: ReadonlyMap<number, Rgb>,
  after: ReadonlyMap<number, Rgb>,
  stops?: ReadonlyMap<number, number>,
): Map<number, Rgb> {
  const gains = new Map<number, Rgb>();
  for (const [id, gain] of now) {
    const from = before.get(id) ?? [1, 1, 1];
    const to = after.get(id) ?? [1, 1, 1];
    const wanted = stops?.get(id);
    gains.set(
      id,
      gain.map((value, channel) =>
        wanted === undefined
          ? (value / (from[channel] || 1)) * to[channel]
          : 2 ** wanted * to[channel],
      ) as Rgb,
    );
  }
  return gains;
}

const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value));
