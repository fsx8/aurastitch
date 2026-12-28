/** The column of Photos: all photos, or the settings of the selected ones. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useI18n, useTr } from "../../../i18n";
import { pathBaseName } from "../../../lib/paths";
import { yawPitchRollDegFromRotationMatrix } from "../../math/euler";
import { DEFAULT_OPTIMIZE } from "../../panels/OptimizerPanel";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import type { PeEngine, PhotoAngles } from "../../renderer/PeEngine";
import { Checkbox } from "../controls/Checkbox";
import { BackIcon, ChevronIcon, LensIcon, PhotosIcon, PointsIcon } from "../icons";
import { usePictureState } from "../pictureState";
import { LightSliders, PositionSliders } from "./PhotoSliders";
import { type PhotoLink, usePhotoLinks } from "./usePhotoLinks";
import "./photos.css";

type Photo = ProjectStateResponse["project"]["images"][number];

export type PhotosColumnProps = {
  projectState: ProjectStateResponse;
  selected: ReadonlySet<number>;
  engine: PeEngine | null;
  commits: EditorCommits;
  onSelect: (ids: number[]) => void;
  onBeforeInclude: () => void;
  onOpenGroup: (group: "alignment" | "lens") => void;
  /** The problem card, above everything. */
  children?: React.ReactNode;
};

export function PhotosColumn(props: PhotosColumnProps) {
  const tr = useTr();
  const { projectState, selected, commits, onSelect } = props;
  const { project } = projectState;
  const photos = project.images.filter((photo) => selected.has(photo.id));
  const links = usePhotoLinks(projectState);
  const numberOf = (id: number) => project.images.findIndex((photo) => photo.id === id) + 1;
  const include = (ids: number[], enabled: boolean) => {
    props.onBeforeInclude();
    void commits.run("project_set_images_enabled", { image_ids: ids, enabled });
  };

  return (
    <>
      {photos.length > 0 ? (
        <div className="pw-column-head">
          <button
            type="button"
            className="pw-icon"
            aria-label={tr("Back")}
            title={tr("Back")}
            onClick={() => onSelect([])}
          >
            <BackIcon />
          </button>
          <h2>
            {photos.length === 1
              ? tr("Photo {number}", { number: numberOf(photos[0].id) })
              : tr("{count} photos selected", { count: photos.length })}
          </h2>
        </div>
      ) : null}
      <div className="pw-scroll">
        {props.children}
        {photos.length === 0 ? (
          <Everything {...props} links={links} onInclude={include} />
        ) : (
          <Selected
            key={photos.map((photo) => photo.image.path).join()}
            {...props}
            photos={photos}
            links={photos.length === 1 ? (links?.get(photos[0].id) ?? []) : null}
            numberOf={numberOf}
            onInclude={include}
          />
        )}
      </div>
    </>
  );
}

function AllPhotosRow() {
  const tr = useTr();
  const setAllPhotos = usePictureState((state) => state.setAllPhotos);
  return (
    <button type="button" data-opens="all-photos" onClick={() => setAllPhotos(true)}>
      <PhotosIcon />
      <span>{tr("Table of all photos")}</span>
      <ChevronIcon />
    </button>
  );
}

function Everything(
  props: PhotosColumnProps & {
    links: Map<number, PhotoLink[]> | null;
    onInclude: (ids: number[], enabled: boolean) => void;
  },
) {
  const tr = useTr();
  const { engine, links } = props;
  const photos = props.projectState.project.images;
  return (
    <>
      <section className="pw-sec">
        <h2>{tr("Photos")}</h2>
        <p className="pw-hint">
          {tr("Click a photo in the picture to see its outline and settings.")}
        </p>
        <ul className="pw-photo-list">
          {photos.map((photo, index) => {
            const count = links?.get(photo.id)?.length ?? 0;
            const label = tr("Photo {number}", { number: index + 1 });
            return (
              <li
                key={photo.image.path}
                onPointerEnter={() => engine?.hoverPhoto(photo.id)}
                onPointerLeave={() => engine?.hoverPhoto(null)}
              >
                <Checkbox
                  checked={photo.enabled}
                  label={tr("Use photo {number}", { number: index + 1 })}
                  hideLabel
                  onChange={(enabled) => props.onInclude([photo.id], enabled)}
                />
                <button
                  type="button"
                  title={pathBaseName(photo.image.path)}
                  onFocus={() => engine?.hoverPhoto(photo.id)}
                  onBlur={() => engine?.hoverPhoto(null)}
                  onClick={() => props.onSelect([photo.id])}
                >
                  <span>{label}</span>
                  <small>
                    {photo.unplaced
                      ? tr("not connected")
                      : !photo.enabled
                        ? tr("left out")
                        : links === null
                          ? ""
                          : count === 1
                            ? tr("1 link")
                            : tr("{count} links", { count })}
                  </small>
                </button>
              </li>
            );
          })}
        </ul>
      </section>
      <nav className="pw-sec pw-rows" aria-label={tr("More settings")}>
        <AllPhotosRow />
        <button type="button" data-group="alignment" onClick={() => props.onOpenGroup("alignment")}>
          <PointsIcon />
          <span>{tr("Alignment")}</span>
          <ChevronIcon />
        </button>
        <button type="button" data-group="lens" onClick={() => props.onOpenGroup("lens")}>
          <LensIcon />
          <span>{tr("Lens and camera")}</span>
          <ChevronIcon />
        </button>
      </nav>
    </>
  );
}

function Selected(
  props: PhotosColumnProps & {
    photos: Photo[];
    /** Only for a single photo. */
    links: PhotoLink[] | null;
    numberOf: (id: number) => number;
    onInclude: (ids: number[], enabled: boolean) => void;
  },
) {
  const tr = useTr();
  const { locale } = useI18n();
  const { photos, engine, commits, links, numberOf } = props;
  const { project } = props.projectState;
  const openPair = usePictureState((state) => state.openPair);
  const ids = photos.map((photo) => photo.id);
  const one = photos.length === 1 ? photos[0] : null;

  const angles = React.useMemo(() => {
    const poses = project.camera_solution?.poses ?? {};
    return new Map<number, PhotoAngles>(
      Object.entries(poses).map(([id, pose]) => [
        Number(id),
        yawPitchRollDegFromRotationMatrix(pose.rotation),
      ]),
    );
  }, [project.camera_solution]);
  const placed = photos.filter((photo) => photo.enabled && angles.has(photo.id));

  const optimize = project.optimize ?? DEFAULT_OPTIMIZE;
  const fixed = new Set(optimize.fixed_images ?? []);
  const othersFixed = [...fixed].some((id) => !ids.includes(id));
  const setFixed = (keep: boolean) => {
    const next = new Set(fixed);
    for (const id of ids) {
      if (keep) next.add(id);
      else next.delete(id);
    }
    void commits.run("project_set_optimize", {
      settings: { ...optimize, fixed_images: [...next].sort((a, b) => a - b) },
    });
  };

  const lens = one ? lensText(one) : "";
  return (
    <>
      <section className="pw-sec">
        {one ? (
          <p className="pw-hint pw-photo-file" title={one.image.path}>
            {pathBaseName(one.image.path)}
          </p>
        ) : null}
        <Checkbox
          checked={mixed(photos.map((photo) => photo.enabled))}
          label={tr("Use in the panorama")}
          onChange={(enabled) => props.onInclude(ids, enabled)}
        />
        <LightSliders project={project} photos={photos} engine={engine} commits={commits} />
      </section>
      {links ? (
        <section className="pw-sec">
          <h2>{tr("Connected to")}</h2>
          {links.length === 0 ? (
            <p className="pw-hint">{tr("No other photo yet")}</p>
          ) : (
            <ul className="pw-photo-list">
              {links.map((link) => (
                <li
                  key={link.other}
                  onPointerEnter={() => engine?.hoverPhoto(link.other)}
                  onPointerLeave={() => engine?.hoverPhoto(null)}
                >
                  <button
                    type="button"
                    title={tr("Show the matching points of this pair")}
                    onFocus={() => engine?.hoverPhoto(link.other)}
                    onBlur={() => engine?.hoverPhoto(null)}
                    onClick={() => openPair([ids[0], link.other])}
                  >
                    <span>{tr("Photo {number}", { number: numberOf(link.other) })}</span>
                    <small>
                      {link.points === 1
                        ? tr("1 point")
                        : tr("{count} points", { count: link.points })}
                      {link.errorPx === null
                        ? ""
                        : `, ${link.errorPx.toLocaleString(locale === "pseudo" ? "en" : locale, {
                            minimumFractionDigits: 1,
                            maximumFractionDigits: 1,
                          })} px`}
                    </small>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>
      ) : null}
      <section className="pw-sec">
        <h2>{tr("Position")}</h2>
        {placed.length > 0 ? (
          <PositionSliders photos={placed} engine={engine} angles={angles} />
        ) : (
          <p className="pw-hint">{tr("It gets one when the photos are lined up.")}</p>
        )}
        <Checkbox
          checked={mixed(ids.map((id) => fixed.has(id)))}
          label={one ? tr("Keep this photo fixed") : tr("Keep these photos fixed")}
          title={tr("Lining up leaves it where it is and moves the others")}
          disabled={placed.length === 0}
          onChange={setFixed}
        />
        {othersFixed && placed.some((photo) => !fixed.has(photo.id)) ? (
          <p className="pw-hint">
            {tr("While another photo is kept fixed, a move here counts when you line up again.")}
          </p>
        ) : null}
      </section>
      <nav className="pw-sec pw-rows" aria-label={tr("More settings")}>
        <button
          type="button"
          data-group="lens"
          title={lens}
          onClick={() => props.onOpenGroup("lens")}
        >
          <LensIcon />
          <span>
            {tr("Lens and camera")}
            {lens ? <small>{lens}</small> : null}
          </span>
          <ChevronIcon />
        </button>
        <AllPhotosRow />
      </nav>
    </>
  );
}

function lensText(photo: Photo): string {
  const { exif } = photo;
  const focal = exif?.focal_length_mm;
  return [exif?.lens_model, typeof focal === "number" ? `${Math.round(focal)} mm` : null]
    .filter(Boolean)
    .join(", ");
}

/** One value for all, or null where they differ. */
export function mixed(values: boolean[]): boolean | null {
  return values.every((value) => value === values[0]) ? (values[0] ?? false) : null;
}
