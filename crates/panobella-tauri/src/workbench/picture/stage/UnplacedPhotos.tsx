import type { ProjectStateResponse } from "../../../app/types";
import { useTr } from "../../../i18n";
import type { AlignmentStatus } from "../status/alignmentStatus";
import { usePhotoThumb } from "../strip/usePhotoThumb";

const SHOWN = 3;

/** Photos that did not connect, in the corner of the stage. */
export function UnplacedPhotos(props: {
  photos: ProjectStateResponse["project"]["images"];
  unplaced: AlignmentStatus["unplaced"];
  selected: ReadonlySet<number>;
  onSelect: (ids: number[]) => void;
}) {
  const tr = useTr();
  const { photos, unplaced } = props;
  if (unplaced.length === 0) return null;
  const more = unplaced.length - SHOWN;
  return (
    <div className="pw-unplaced" data-many={unplaced.length > 1 ? "" : undefined}>
      {unplaced.slice(0, SHOWN).map(({ id, number }) => (
        <Card
          key={id}
          id={id}
          path={photos[number - 1].image.path}
          label={tr("Photo {number}, not placed yet", { number })}
          selected={props.selected.has(id)}
          onClick={() => props.onSelect([id])}
        />
      ))}
      {more > 0 ? <small>{tr("and {count} more", { count: more })}</small> : null}
    </div>
  );
}

function Card(props: {
  id: number;
  path: string;
  label: string;
  selected: boolean;
  onClick: () => void;
}) {
  const url = usePhotoThumb({ id: props.id, path: props.path });
  return (
    <button type="button" aria-pressed={props.selected} onClick={props.onClick}>
      {url ? <img src={url} alt="" draggable={false} /> : <i />}
      <span>{props.label}</span>
    </button>
  );
}
