/** What the keys for zoom and Space act on: the panorama or a flat photo. */
export type StageView = {
  panHeld: boolean;
  readonly canvasElement: HTMLElement | null;
  zoomAt: (x: number, y: number, factor: number) => void;
  resetView: () => void;
};
