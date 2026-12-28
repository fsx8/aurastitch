import React from "react";
import { appPreviewImage } from "../../../runtime";

/** Long edge of the small pictures; enough for a doubled 100 px thumbnail and
 * for the photos that lie side by side during alignment. */
const THUMB_SIZE = 512;
const KEEP = 400;

type Thumb = { url: string; width: number; height: number };

const loaded = new Map<string, Thumb>();
const loading = new Map<string, Promise<Thumb | null>>();

/** The small picture and the full size of a photo. */
export function loadPhotoThumb(path: string, imageId: number): Promise<Thumb | null> {
  const known = loaded.get(path);
  if (known) return Promise.resolve(known);
  const running = loading.get(path);
  if (running) return running;
  const job = appPreviewImage("load_image_preview_by_id", {
    image_id: imageId,
    max_dimension: THUMB_SIZE,
  })
    .then((image) => {
      const thumb = {
        url: image.url,
        width: Number(image.original_width),
        height: Number(image.original_height),
      };
      loaded.set(path, thumb);
      // The oldest go first. An element that shows one keeps its pixels.
      for (const old of loaded.keys()) {
        if (loaded.size <= KEEP) break;
        loaded.delete(old);
      }
      return thumb;
    })
    .catch(() => null)
    .finally(() => loading.delete(path));
  loading.set(path, job);
  return job;
}

/** The small picture of a photo, shared by everything that shows one. It is
 * kept by file, because the id of a photo changes when the order does. */
export function usePhotoThumb(photo: { id: number; path: string }, wanted = true): string | null {
  const { id, path } = photo;
  const [shown, setShown] = React.useState(() => ({ path, url: loaded.get(path)?.url ?? null }));
  React.useEffect(() => {
    if (!wanted) return;
    let active = true;
    void loadPhotoThumb(path, id).then((thumb) => {
      const url = thumb?.url ?? null;
      if (active) setShown((before) => (before.url === url ? before : { path, url }));
    });
    return () => {
      active = false;
    };
  }, [id, path, wanted]);
  return shown.path === path ? shown.url : null;
}
