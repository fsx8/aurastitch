/** Finds the detail of one photo in another by comparing a small patch. The
 * positions of the photos say where to look and how the patch is turned. */

type Place = [number, number];

/** A part of a photo in shades of grey. */
export type GreyPart = {
  width: number;
  height: number;
  /** Pixels of the whole photo for one pixel here, and where the part begins. */
  scale: number;
  x: number;
  y: number;
  data: Float32Array;
};

/** Half the side of the patch and of the area searched, in pixels of the part. */
export const PATCH = 10;
export const SEARCH = 24;
/** From here on the two patches show the same thing. */
export const SURE = 0.82;
/** A second place that looks nearly as similar makes the first one a guess. */
const RIVAL = 0.96;
/** Below this there is nothing to hold on to, such as clear sky. */
const LEAST_CONTRAST = 3;

export type Partner = { at: Place; sure: boolean };

export function findPartner(
  from: GreyPart,
  to: GreyPart,
  at: Place,
  map: (at: Place) => Place | null,
): Partner | null {
  const start = map(at);
  if (!start) return null;
  const patch: number[] = [];
  const places: number[] = [];
  for (let dy = -PATCH; dy <= PATCH; dy += 1) {
    for (let dx = -PATCH; dx <= PATCH; dx += 1) {
      const source: Place = [at[0] + dx * from.scale, at[1] + dy * from.scale];
      const value = sample(
        from,
        (source[0] - from.x) / from.scale,
        (source[1] - from.y) / from.scale,
      );
      const there = map(source);
      if (value === null || !there) continue;
      patch.push(value);
      places.push((there[0] - to.x) / to.scale, (there[1] - to.y) / to.scale);
    }
  }
  const guess: Partner = { at: start, sure: false };
  const count = patch.length;
  if (count < (2 * PATCH + 1) ** 2 / 2) return guess;
  const mean = patch.reduce((sum, value) => sum + value, 0) / count;
  let energy = 0;
  for (let i = 0; i < count; i += 1) {
    patch[i] -= mean;
    energy += patch[i] * patch[i];
  }
  if (Math.sqrt(energy / count) < LEAST_CONTRAST) return guess;

  const side = 2 * SEARCH + 1;
  const scores = new Float32Array(side * side).fill(-1);
  let best = -1;
  for (let row = 0; row < side; row += 1) {
    for (let column = 0; column < side; column += 1) {
      let sum = 0;
      let squares = 0;
      let product = 0;
      let i = 0;
      for (; i < count; i += 1) {
        const x = places[2 * i] + column - SEARCH;
        const y = places[2 * i + 1] + row - SEARCH;
        const value = sample(to, x, y);
        if (value === null) break;
        sum += value;
        squares += value * value;
        product += value * patch[i];
      }
      if (i < count) continue;
      const spread = squares - (sum * sum) / count;
      if (spread <= count) continue;
      const k = row * side + column;
      scores[k] = product / Math.sqrt(spread * energy);
      if (best < 0 || scores[k] > scores[best]) best = k;
    }
  }
  if (best < 0 || scores[best] < SURE) return guess;
  const [row, column] = [Math.floor(best / side), best % side];
  for (let k = 0; k < scores.length; k += 1) {
    const far = Math.max(Math.abs(Math.floor(k / side) - row), Math.abs((k % side) - column));
    if (far > 3 && scores[k] > scores[best] * RIVAL) return guess;
  }
  // At the rim of the search the real place may lie beyond it.
  if (row === 0 || column === 0 || row === side - 1 || column === side - 1) return guess;
  const dx = column - SEARCH + peak(scores[best - 1], scores[best], scores[best + 1]);
  const dy = row - SEARCH + peak(scores[best - side], scores[best], scores[best + side]);
  return { at: [start[0] + dx * to.scale, start[1] + dy * to.scale], sure: true };
}

/** Where a curve through three neighbours is highest, from the middle one. */
function peak(before: number, middle: number, after: number): number {
  const bend = before - 2 * middle + after;
  return bend < 0 ? Math.min(0.5, Math.max(-0.5, (0.5 * (before - after)) / bend)) : 0;
}

function sample(part: GreyPart, x: number, y: number): number | null {
  const x0 = Math.floor(x);
  const y0 = Math.floor(y);
  if (x0 < 0 || y0 < 0 || x0 + 1 >= part.width || y0 + 1 >= part.height) return null;
  const [u, v] = [x - x0, y - y0];
  const k = y0 * part.width + x0;
  const { data, width } = part;
  return (
    (data[k] * (1 - u) + data[k + 1] * u) * (1 - v) +
    (data[k + width] * (1 - u) + data[k + width + 1] * u) * v
  );
}

/** The surroundings of a place in a photo that is loaded as a picture. */
export function greyPart(
  picture: HTMLImageElement,
  photo: { width: number; height: number },
  middle: Place,
  reach: number,
): GreyPart | null {
  const scale = photo.width / picture.naturalWidth;
  const x0 = Math.max(0, Math.floor(middle[0] / scale) - reach);
  const y0 = Math.max(0, Math.floor(middle[1] / scale) - reach);
  const width = Math.min(picture.naturalWidth - x0, 2 * reach);
  const height = Math.min(picture.naturalHeight - y0, 2 * reach);
  if (width < 2 || height < 2) return null;
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (!context) return null;
  context.drawImage(picture, x0, y0, width, height, 0, 0, width, height);
  const pixels = context.getImageData(0, 0, width, height).data;
  const data = new Float32Array(width * height);
  for (let i = 0; i < data.length; i += 1) {
    data[i] = 0.3 * pixels[4 * i] + 0.59 * pixels[4 * i + 1] + 0.11 * pixels[4 * i + 2];
  }
  return { width, height, scale, x: x0 * scale, y: y0 * scale, data };
}
