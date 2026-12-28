/** Tells when the picture on the stage has come to rest: nothing moves, and it
 * differs from the last time. Work that would disturb a drag waits for this. */

import type { PeEngine } from "../../renderer/PeEngine";

const REST_MS = 220;

export class StageIdle {
  private listeners = new Set<(engine: PeEngine) => void>();
  private followers = new Set<(engine: PeEngine) => void>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private seen = "";
  private reported = "";
  private engine: PeEngine | null = null;

  /** Runs `listener` at every rest, and once now if the picture rests already. */
  subscribe(listener: (engine: PeEngine) => void): () => void {
    this.listeners.add(listener);
    if (this.engine && this.reported === this.seen && this.seen !== "") listener(this.engine);
    return () => this.listeners.delete(listener);
  }

  /** Runs `place` with every drawn frame, so that what lies over the picture
   * moves with it. */
  follow(place: (engine: PeEngine) => void): () => void {
    this.followers.add(place);
    if (this.engine) place(this.engine);
    return () => this.followers.delete(place);
  }

  /** Call after every drawn frame. */
  drawn(engine: PeEngine): void {
    this.engine = engine;
    for (const place of this.followers) place(engine);
    const { scene } = engine;
    const { view } = scene;
    const now = [
      view.projection,
      view.baseW,
      view.baseH,
      view.rectilinearHfovDeg,
      Object.values(view.settings).join(),
      view.globalRot.flat().join(),
      Object.values(engine.cropOrCanvas).join(),
      scene
        .drawable()
        .map((photo) => `${photo.id}:${photo.imgW}:${photo.rotWorldFromCam[0].join()}`)
        .join(),
      engine.textureCache?.bytesResident ?? 0,
      engine.sizesKnown,
    ].join("|");
    if (now === this.seen) return;
    this.seen = now;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = setTimeout(this.rest, REST_MS);
  }

  /** The stage is gone. */
  stop(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
    this.engine = null;
    this.seen = "";
    this.reported = "";
  }

  private readonly rest = (): void => {
    this.timer = null;
    const { engine } = this;
    if (!engine) return;
    if (engine.busy) {
      this.timer = setTimeout(this.rest, REST_MS);
      return;
    }
    // Also when a change was undone before the rest: listeners keep what they
    // were told in between.
    this.reported = this.seen;
    for (const listener of this.listeners) listener(engine);
  };
}
