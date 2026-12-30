import markUrl from "../../../src-tauri/icons/mark.svg";
import { useAppStore } from "../../app/store";
import { useTr } from "../../i18n";
import { projectName } from "../../lib/paths";
import { recentPicture } from "./recentPictures";

/** The window before there are photos. */
export function StartScreen(props: {
  recent: string[];
  onChoose: () => void;
  onOpen: (path: string) => void;
  onTrySample?: () => void;
  loadingSample?: boolean;
}) {
  const tr = useTr();
  const over = useAppStore((store) => store.dropActive);
  return (
    <div className="pw-start">
      <img className="pw-start-mark" src={markUrl} alt="" aria-hidden="true" />
      <button
        type="button"
        className="pw-drop"
        data-over={over ? "" : undefined}
        onClick={props.onChoose}
      >
        <strong>{tr("Drop the photos of one panorama here")}</strong>
        <span>
          {tr("They are lined up and joined right away. Your originals stay as they are.")}
        </span>
        <span className="pw-btn pw-primary pw-large">{tr("Choose photos…")}</span>
        <small>{tr("RAW, TIFF, JPEG, PNG or EXR")}</small>
      </button>
      {props.onTrySample ? (
        <div className="pw-sample">
          <button
            type="button"
            className="pw-btn"
            disabled={props.loadingSample}
            onClick={props.onTrySample}
          >
            {props.loadingSample
              ? tr("Downloading sample photos…")
              : tr("Try it with sample photos")}
          </button>
          <small>{tr("Downloads 6 small river photos once (~500 KB)")}</small>
        </div>
      ) : null}
      {props.recent.length > 0 ? (
        <section className="pw-recent">
          <h2>{tr("Recent")}</h2>
          <ul>
            {props.recent.slice(0, 4).map((path) => (
              <Recent key={path} path={path} onOpen={props.onOpen} />
            ))}
          </ul>
        </section>
      ) : null}
    </div>
  );
}

function Recent(props: { path: string; onOpen: (path: string) => void }) {
  const tr = useTr();
  const picture = recentPicture(props.path);
  const name = projectName(props.path);
  return (
    <li>
      <button type="button" title={props.path} onClick={() => props.onOpen(props.path)}>
        {picture ? (
          <img src={picture.url} alt="" />
        ) : (
          <span className="pw-nopicture" aria-hidden="true" />
        )}
        <strong>{name}</strong>
        {picture ? <small>{tr("{count} photos", { count: picture.photos })}</small> : null}
      </button>
    </li>
  );
}
