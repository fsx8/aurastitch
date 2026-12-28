import { appPreviewImage, revokePreviewUrl } from "../../../runtime";
import { RASTER_PX } from "./maskRaster";

export type PhotoPreview = { url: string; width: number; height: number };

/** Large previews to keep, so that going back to a photo is instant. */
const KEEP = 6;
const kept = new Map<string, Promise<PhotoPreview | null>>();

export function loadPhotoPreview(path: string, id: number): Promise<PhotoPreview | null> {
  const known = kept.get(path);
  if (known) {
    kept.delete(path);
    kept.set(path, known);
    return known;
  }
  const job = appPreviewImage("load_image_preview_by_id", {
    image_id: id,
    max_dimension: RASTER_PX,
  })
    .then((image) => ({
      url: image.url,
      width: Number(image.original_width),
      height: Number(image.original_height),
    }))
    .catch(() => {
      kept.delete(path);
      return null;
    });
  kept.set(path, job);
  for (const [old, preview] of kept) {
    if (kept.size <= KEEP) break;
    kept.delete(old);
    // An element that shows it keeps its pixels.
    void preview.then((image) => revokePreviewUrl(image?.url ?? null));
  }
  return job;
}
