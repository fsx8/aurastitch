/** Full, half or quarter size. The project only holds the size itself, so the
 * full size is remembered here while the program runs. */

export type Size = { width: number; height: number };

export const PARTS = [1, 0.5, 0.25] as const;

export function partOf(size: Size, part: number): Size {
  return {
    width: Math.max(1, Math.round(size.width * part)),
    height: Math.max(1, Math.round(size.height * part)),
  };
}

const fullSizes = new Map<string, Size>();

/** The part of the remembered full size that `now` is. A size that is no part
 * of it is the new full size. */
export function sizePart(project: string, now: Size): { full: Size; part: number } {
  const full = fullSizes.get(project);
  if (full) {
    const part = PARTS.find((value) => {
      const size = partOf(full, value);
      return Math.abs(size.width - now.width) <= 2 && Math.abs(size.height - now.height) <= 2;
    });
    if (part) return { full, part };
  }
  fullSizes.set(project, now);
  return { full: now, part: 1 };
}
