/** Carries a colour setting that is being dragged to the picture, past React
 * and at most once per frame. */

import type { PhotometricSettingsV1 } from "../../../app/types";

type Show = (draft: PhotometricSettingsV1 | null) => void;

export class LiveTone {
  private target: Show | null = null;
  private next: PhotometricSettingsV1 | null = null;
  private frame: number | null = null;

  /** `show` draws the picture with a draft, or null for the project as it is. */
  readonly connect = (show: Show): (() => void) => {
    this.target = show;
    return () => {
      if (this.target === show) this.target = null;
    };
  };

  readonly show = (draft: PhotometricSettingsV1 | null): void => {
    this.next = draft;
    if (this.frame !== null) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = null;
      this.target?.(this.next);
    });
  };
}
