/** Which of the marks, given most important first, would lie nearer than `gap`
 * to one that is kept. */
export function crowded(places: ReadonlyArray<readonly [number, number]>, gap: number): boolean[] {
  // Cells of the size of the gap: only the neighbouring ones can be too near.
  const cells = new Map<string, Array<readonly [number, number]>>();
  return places.map((place) => {
    const [x, y] = [Math.floor(place[0] / gap), Math.floor(place[1] / gap)];
    for (let i = x - 1; i <= x + 1; i += 1) {
      for (let j = y - 1; j <= y + 1; j += 1) {
        for (const kept of cells.get(`${i},${j}`) ?? []) {
          if (Math.hypot(kept[0] - place[0], kept[1] - place[1]) < gap) return true;
        }
      }
    }
    const cell = cells.get(`${x},${y}`);
    if (cell) cell.push(place);
    else cells.set(`${x},${y}`, [place]);
    return false;
  });
}
