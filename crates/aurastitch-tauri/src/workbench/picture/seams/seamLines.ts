/** Lines along the borders of a label map: where one photo ends and the next
 * begins. */

export type LabelMap = { width: number; height: number; labels: ArrayLike<number> };

/** No photo. */
export const NO_LABEL = 65535;

/** Wider maps are thinned out; the lines are smoothed anyway. */
const MAX_COLUMNS = 1200;
/** Specks with a shorter border than this are left out. */
const MIN_EDGES = 10;
const SMOOTH = 3;

/**
 * An SVG path in shares of the map's size times 1000. With `outer`, borders to
 * places without a label count too.
 */
export function borderPath(map: LabelMap, outer = false): string {
  const thin = Math.max(1, Math.ceil(map.width / MAX_COLUMNS));
  const w = Math.max(1, Math.floor(map.width / thin));
  const h = Math.max(1, Math.floor(map.height / thin));
  const label = (x: number, y: number) => {
    if (x < 0 || y < 0 || x >= w || y >= h) return NO_LABEL;
    return map.labels[y * thin * map.width + x * thin];
  };
  const differ = (a: number, b: number) => a !== b && (outer || (a !== NO_LABEL && b !== NO_LABEL));
  // Edges between the corners of the cells: to the right and down.
  const row = w + 1;
  const right = new Uint8Array(row * (h + 1));
  const down = new Uint8Array(row * (h + 1));
  for (let y = 0; y <= h; y += 1) {
    for (let x = 0; x <= w; x += 1) {
      const here = label(x, y);
      if (x < w && differ(here, label(x, y - 1))) right[y * row + x] = 1;
      if (y < h && differ(here, label(x - 1, y))) down[y * row + x] = 1;
    }
  }
  /** The corners that an unused edge leads to. */
  const next = (at: number): number[] => {
    const to: number[] = [];
    if (right[at]) to.push(at + 1);
    if (down[at]) to.push(at + row);
    if (at % row > 0 && right[at - 1]) to.push(at - 1);
    if (at >= row && down[at - row]) to.push(at - row);
    return to;
  };
  const use = (a: number, b: number) => {
    const [low, high] = a < b ? [a, b] : [b, a];
    if (high - low === 1) right[low] = 0;
    else down[low] = 0;
  };

  const ends = new Uint8Array(row * (h + 1));
  const starts: number[] = [];
  for (let at = 0; at < ends.length; at += 1) {
    const count = next(at).length;
    if (count === 1 || count > 2) {
      ends[at] = 1;
      starts.push(at);
    }
  }
  const lines: Array<{ corners: number[]; closed: boolean }> = [];
  const walk = (from: number, first: number) => {
    const corners = [from, first];
    use(from, first);
    let at = first;
    while (!ends[at]) {
      const to = next(at)[0];
      if (to === undefined) break;
      use(at, to);
      corners.push(to);
      at = to;
    }
    lines.push({ corners, closed: corners.length > 2 && at === from });
  };
  for (const start of starts) {
    // A line may come back to its start and use two of its edges.
    for (let first = next(start)[0]; first !== undefined; first = next(start)[0]) {
      walk(start, first);
    }
  }
  // What is left are rings without a beginning.
  for (let at = 0; at < ends.length; at += 1) {
    if (right[at]) walk(at, at + 1);
  }

  let path = "";
  for (const { corners, closed } of lines) {
    if (closed && corners.length < MIN_EDGES) continue;
    path += smoothLine(corners, closed, row, 1000 / w, 1000 / h);
  }
  return path;
}

function smoothLine(
  corners: number[],
  closed: boolean,
  row: number,
  scaleX: number,
  scaleY: number,
): string {
  const count = closed ? corners.length - 1 : corners.length;
  const point = (index: number): string => {
    // The ends stay where they are, or lines that meet would come apart.
    const reach = closed ? SMOOTH : Math.min(SMOOTH, index, count - 1 - index);
    let x = 0;
    let y = 0;
    for (let i = index - reach; i <= index + reach; i += 1) {
      const corner = corners[((i % count) + count) % count];
      x += corner % row;
      y += Math.floor(corner / row);
    }
    const n = 2 * reach + 1;
    return `${((x / n) * scaleX).toFixed(2)} ${((y / n) * scaleY).toFixed(2)}`;
  };
  let path = `M${point(0)}`;
  for (let i = 2; i < count - 1; i += 2) path += `L${point(i)}`;
  return closed ? `${path}Z` : `${path}L${point(count - 1)}`;
}
