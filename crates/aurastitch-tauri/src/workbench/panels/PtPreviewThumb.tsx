import React from "react";
import { appPreviewImage, revokePreviewUrl, type PreviewImage } from "../../runtime";

/**
 * Shared source-image thumbnail (panels: Project Assistant strip,
 * Source Images table, Crop strip). Loads through the binary preview seam
 * (`load_image_preview_by_id`); the URL reference is released on unmount.
 *
 * With `warped` set, the thumb is fetched through
 * `image_render_warped_thumb` first — the backend warps it with the solved
 * pose when a solution exists, or with the project's current lens
 * assumption pre-align (identity pose + lens-group params) — and falls back
 * to the unwarped preview if the warp command fails. `warpStateKey` should
 * change whenever the solution state changes so thumbnails re-fetch.
 */
export function PtPreviewThumb(props: {
  imageId: number;
  path: string;
  maxDimension?: number;
  className?: string;
  alt?: string;
  warped?: boolean;
  warpStateKey?: string | number;
}) {
  const [thumb, setThumb] = React.useState<string | null>(null);
  const maxDimension = props.maxDimension ?? 96;
  React.useEffect(() => {
    let cancelled = false;
    let loaded: string | null = null;
    const fetchPreview = (command: string) =>
      appPreviewImage(command, {
        image_id: props.imageId,
        max_dimension: maxDimension,
      }).then((result: PreviewImage) => {
        if (cancelled) {
          revokePreviewUrl(result.url);
          return;
        }
        loaded = result.url;
        setThumb(result.url);
      });
    const load = props.warped
      ? fetchPreview("image_render_warped_thumb").catch(() => {
          if (cancelled) return;
          if (loaded) {
            revokePreviewUrl(loaded);
            loaded = null;
          }
          return fetchPreview("load_image_preview_by_id");
        })
      : fetchPreview("load_image_preview_by_id");
    load.catch(() => {
      if (!cancelled) setThumb(null);
    });
    return () => {
      cancelled = true;
      if (loaded) revokePreviewUrl(loaded);
    };
  }, [props.imageId, props.path, maxDimension, props.warped, props.warpStateKey]);
  return (
    <div className={props.className ? `pt-thumb ${props.className}` : "pt-thumb"}>
      {thumb ? <img src={thumb} alt={props.alt ?? ""} draggable={false} /> : null}
    </div>
  );
}

/** File name of a path (slash- and backslash-aware). */
export function fileNameOf(path: string): string {
  const idx = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return idx >= 0 ? path.slice(idx + 1) : path;
}
