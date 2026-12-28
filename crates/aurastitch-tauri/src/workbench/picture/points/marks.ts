/** Marks that lie on photos: white or yellow, always with a dark edge, so that
 * they can be seen on every picture and in both themes. */

export type MarkColors = { good: string; bad: string; chosen: string; edge: string; text: string };

export function markColors(element: Element): MarkColors {
  const tokens = getComputedStyle(element);
  const token = (name: string, fallback: string) =>
    tokens.getPropertyValue(name).trim() || fallback;
  return {
    good: "#ffffff",
    bad: token("--pw-point-bad", "#ffbf3f"),
    chosen: token("--pw-mark", "#2390cc"),
    edge: "rgb(0 0 0 / 0.62)",
    text: "#1d1400",
  };
}

/** Clears a canvas of the size of its element, in CSS pixels. */
export function freshCanvas(
  canvas: HTMLCanvasElement,
  width: number,
  height: number,
): CanvasRenderingContext2D | null {
  const density = window.devicePixelRatio || 1;
  const [w, h] = [Math.round(width * density), Math.round(height * density)];
  if (canvas.width !== w) canvas.width = w;
  if (canvas.height !== h) canvas.height = h;
  const context = canvas.getContext("2d");
  if (!context) return null;
  context.setTransform(density, 0, 0, density, 0, 0);
  context.clearRect(0, 0, width, height);
  context.lineCap = "round";
  context.lineJoin = "round";
  return context;
}

/** A line, or several with the same look: dark edge first, color above it. */
export function strokeOver(
  context: CanvasRenderingContext2D,
  path: Path2D,
  width: number,
  color: string,
  edge: string,
): void {
  context.strokeStyle = edge;
  context.lineWidth = width + 2.6;
  context.stroke(path);
  context.strokeStyle = color;
  context.lineWidth = width;
  context.stroke(path);
}

export function ring(path: Path2D, x: number, y: number, radius: number): void {
  path.moveTo(x + radius, y);
  path.arc(x, y, radius, 0, 2 * Math.PI);
}
