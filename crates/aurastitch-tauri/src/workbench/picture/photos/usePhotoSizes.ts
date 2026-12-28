import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { appInvoke } from "../../../runtime";

const known = new Map<string, string>();
const AT_ONCE = 10;

/** Width and height of the photo files by path, read in small groups. */
export function usePhotoSizes(
  photos: ProjectStateResponse["project"]["images"],
): ReadonlyMap<string, string> {
  const [sizes, setSizes] = React.useState<ReadonlyMap<string, string>>(() => new Map(known));
  const paths = photos.map((photo) => photo.image.path).join("\n");
  React.useEffect(() => {
    let active = true;
    const wanted = paths.split("\n").filter((path) => path && !known.has(path));
    void (async () => {
      for (let at = 0; active && at < wanted.length; at += AT_ONCE) {
        await Promise.all(
          wanted.slice(at, at + AT_ONCE).map(async (path) => {
            try {
              const size = await appInvoke<{ width: number; height: number }>("image_dimensions", {
                path,
              });
              known.set(path, `${size.width}×${size.height}`);
            } catch {
              // A file that cannot be read keeps an empty cell.
            }
          }),
        );
        if (active) setSizes(new Map(known));
      }
    })();
    return () => {
      active = false;
    };
  }, [paths]);
  return sizes;
}
