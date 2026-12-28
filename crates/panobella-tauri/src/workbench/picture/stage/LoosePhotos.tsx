import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { usePhotoThumb } from "../strip/usePhotoThumb";

type Photo = ProjectStateResponse["project"]["images"][number];

/** The photos side by side, as long as they have no places. It lies over the
 * stage and fades when the panorama is there. */
export function LoosePhotos(props: { photos: Photo[]; shown: boolean }) {
  const { photos, shown } = props;
  const ref = React.useRef<HTMLDivElement | null>(null);
  const columns = Math.max(1, Math.min(photos.length, Math.ceil(Math.sqrt(photos.length * 1.4))));
  React.useEffect(() => {
    ref.current?.style.setProperty("--columns", String(columns));
    ref.current?.style.setProperty("--rows", String(Math.ceil(photos.length / columns)));
  }, [columns, photos.length]);
  return (
    <div ref={ref} className="pw-loose" data-shown={shown ? "" : undefined} aria-hidden="true">
      <div>
        {photos.map((photo) => (
          <Loose key={photo.image.path} photo={photo} wanted={shown} />
        ))}
      </div>
    </div>
  );
}

function Loose(props: { photo: Photo; wanted: boolean }) {
  const { id, image } = props.photo;
  const url = usePhotoThumb({ id, path: image.path }, props.wanted);
  return <span>{url ? <img src={url} alt="" draggable={false} /> : null}</span>;
}
