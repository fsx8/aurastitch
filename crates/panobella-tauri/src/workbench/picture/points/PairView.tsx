/** Two photos beside each other with the points they share. What follows the
 * pointer is in `PairStage`; React only knows which point is chosen. */

import React from "react";
import { useCpEditorPreferences } from "../../../app/cpEditorPreferences";
import { useAppStore } from "../../../app/store";
import type { ProjectStateResponse } from "../../../app/types";
import { useTr } from "../../../i18n";
import type { SceneImage } from "../../renderer/core/Scene";
import type { PeEngine } from "../../renderer/PeEngine";
import { loadPhotoPreview } from "../masks/photoPreview";
import { usePictureState } from "../pictureState";
import type { StageView } from "../stage/stageView";
import { useLastInput } from "../stage/useLastInput";
import { usePhotoThumb } from "../strip/usePhotoThumb";
import {
  boxOf,
  PairStage,
  type PairData,
  type Place,
  type SideElements,
  type SideIndex,
  type Size,
  stackedIsLarger,
} from "./pairStage";
import { type MatchPoint, pairKey, type PointList, pointKey } from "./pointList";
import { usePointsState } from "./pointsState";
import type { PointActions } from "./usePointActions";
import "./points.css";

type Photo = ProjectStateResponse["project"]["images"][number];

const NO_POINTS: MatchPoint[] = [];
/** The longest edge the backend gives. */
const SHARPEST_PX = 4096;

export function PairView(props: {
  projectState: ProjectStateResponse;
  engine: PeEngine | null;
  pair: [number, number];
  list: PointList;
  actions: PointActions;
  onView: (view: StageView | null) => void;
}) {
  const tr = useTr();
  const { engine, pair, list, actions, onView } = props;
  const { project } = props.projectState;
  const photos = pair.map((id) => project.images.find((photo) => photo.id === id)!) as [
    Photo,
    Photo,
  ];
  const numbers = pair.map((id) => project.images.findIndex((photo) => photo.id === id) + 1) as [
    number,
    number,
  ];
  const found = list.pairs.find((entry) => entry.key === pairKey(...pair));
  const points = found?.points ?? NO_POINTS;
  const chosen = usePointsState((state) => state.point);
  const hovered = usePointsState((state) => state.hoverPoint);
  const half = usePointsState((state) => state.half);
  const brightness = usePointsState((state) => state.brightness);
  const prefs = useCpEditorPreferences();
  const [sizes, setSizes] = React.useState<[Size | null, Size | null]>([null, null]);
  const [failed, setFailed] = React.useState<SideIndex | null>(null);
  const [stacked, setStacked] = React.useState<boolean | null>(null);
  const [sharper, setSharper] = React.useState<SideIndex[]>([]);
  const [missing, setMissing] = React.useState<SideIndex | null>(null);
  useStripSelection(pair);

  const rootRef = React.useRef<HTMLDivElement | null>(null);
  const elements = React.useRef<[SideElements | null, SideElements | null]>([null, null]);
  const stageRef = React.useRef<PairStage | null>(null);
  useLastInput(rootRef);

  const { poses } = project.camera_solution ?? {};
  const data: PairData = React.useMemo(
    () => ({
      points,
      bad: new Set(points.filter((p) => (p.error ?? 0) > list.limit).map((p) => p.key)),
      chosen,
      hovered,
      linked: prefs.link_scrollbars,
      findPartners: prefs.auto_add,
      loupe: { pixels: prefs.loupe_size_px, zoom: prefs.loupe_magnification },
    }),
    [chosen, hovered, list.limit, points, prefs],
  );
  const latest = React.useRef({ actions, data, engine, pair, poses, sizes });
  React.useLayoutEffect(() => {
    latest.current = { actions, data, engine, pair, poses, sizes };
  });

  // How the photos lie is decided once for a pair, so that nothing jumps.
  React.useLayoutEffect(() => {
    const root = rootRef.current;
    const [a, b] = sizes;
    if (stacked !== null || !root || !a || !b) return;
    const boxes = [boxOf(points, 0, a), boxOf(points, 1, b)] as Parameters<
      typeof stackedIsLarger
    >[0];
    setStacked(stackedIsLarger(boxes, { width: root.clientWidth, height: root.clientHeight }));
  }, [points, sizes, stacked]);

  React.useLayoutEffect(() => {
    const [a, b] = elements.current;
    const [sizeA, sizeB] = latest.current.sizes;
    if (stacked === null || !a || !b || !sizeA || !sizeB) return;
    const cameras = (): [SceneImage, SceneImage] | null => {
      const now = latest.current;
      const [i, j] = now.pair.map((id) => now.engine?.scene.getImage(id));
      if (!i || !j || now.pair.some((id) => !now.poses?.[String(id)])) return null;
      return [
        { ...i, imgW: sizeA.width, imgH: sizeA.height },
        { ...j, imgW: sizeB.width, imgH: sizeB.height },
      ];
    };
    const choose = (key: string | null) => usePointsState.getState().set({ point: key });
    const stage = new PairStage([a, b], [sizeA, sizeB], cameras, latest.current.data, {
      onChoose: choose,
      onHalf: (side) => {
        setMissing(side === null ? null : side === 0 ? 1 : 0);
        usePointsState.getState().set({ half: side !== null });
      },
      onAdd: (at: [Place, Place]) => {
        const { actions: now, pair: photosNow } = latest.current;
        void now.add(photosNow, at).then((done) => {
          if (done) choose(pointKey(photosNow, at));
          else stage.forget();
        });
      },
      onMove: (point, side, at) => {
        const ends: [Place, Place] = side === 0 ? [at, point.at[1]] : [point.at[0], at];
        void latest.current.actions.move(point, side, at).then((done) => {
          if (done) choose(pointKey(point.photos, ends));
          else stage.forget();
        });
      },
      onSharper: (side) =>
        setSharper((before) => (before.includes(side) ? before : [...before, side])),
    });
    stageRef.current = stage;
    for (const side of [0, 1] as const) {
      const { picture } = elements.current[side]!;
      if (picture.dataset.sharp !== undefined) stage.pictureLoaded(side, true);
    }
    const first = usePointsState.getState().point;
    if (first) stage.showPoint(first);
    onView(stage);
    return () => {
      stageRef.current = null;
      stage.dispose();
      onView(null);
    };
  }, [onView, stacked]);

  React.useLayoutEffect(() => {
    stageRef.current?.update(data);
  }, [data]);
  // Esc gives up the first half.
  React.useEffect(() => {
    if (!half) {
      stageRef.current?.dropHalf();
      setMissing(null);
    }
  }, [half]);
  // A point chosen in the list comes into view; on a photo it is there already.
  React.useEffect(
    () =>
      usePointsState.subscribe((state, before) => {
        if (state.shown !== before.shown && state.shown)
          stageRef.current?.showPoint(state.shown.key);
      }),
    [],
  );
  React.useLayoutEffect(() => {
    const root = rootRef.current;
    const parts = [
      prefs.auto_contrast ? "contrast(1.15) saturate(1.06)" : "",
      brightness === 0 ? "" : `brightness(${(2 ** brightness).toFixed(3)})`,
    ].filter(Boolean);
    root?.style.setProperty("--look", parts.join(" ") || "none");
  }, [brightness, prefs.auto_contrast]);

  useDeleteKey(() => {
    const now = latest.current;
    const { point: key } = usePointsState.getState();
    const doomed = now.data.points.find((point) => point.key === key);
    if (!doomed) return false;
    void now.actions.remove([doomed]);
    usePointsState.getState().set({ point: null });
    return true;
  });

  const local = (side: SideIndex, event: { clientX: number; clientY: number }): Place => {
    const box = elements.current[side]!.stage.getBoundingClientRect();
    return [event.clientX - box.left, event.clientY - box.top];
  };

  const names = stacked
    ? [tr("Upper photo"), tr("Lower photo")]
    : [tr("Left photo"), tr("Right photo")];
  return (
    <div
      ref={rootRef}
      className="pw-pair-view"
      data-testid="pair-view"
      data-stacked={stacked ? "" : undefined}
      data-ready={stacked === null ? undefined : ""}
    >
      {([0, 1] as const).map((side) => (
        <PairSide
          key={photos[side].image.path}
          photo={photos[side]}
          number={numbers[side]}
          sharpest={sharper.includes(side)}
          onElements={(entry) => {
            elements.current[side] = entry;
          }}
          onSize={(size) =>
            setSizes((before) => {
              const next: typeof before = [...before];
              next[side] = size;
              return next;
            })
          }
          onLoaded={(sharp) => stageRef.current?.pictureLoaded(side, sharp)}
          onFailed={() => setFailed(side)}
          pointer={{
            onPointerDown: (event) => {
              if (event.button > 2) return;
              event.preventDefault();
              event.currentTarget.setPointerCapture?.(event.pointerId);
              elements.current[side]?.cursor.focus({ preventScroll: true });
              stageRef.current?.press(side, local(side, event), event.button !== 0);
            },
            onPointerMove: (event) => stageRef.current?.move(side, local(side, event)),
            onPointerUp: (event) => stageRef.current?.release(local(side, event)),
            onPointerCancel: () => stageRef.current?.cancel(),
            onPointerLeave: () => stageRef.current?.leave(),
            onContextMenu: (event) => event.preventDefault(),
          }}
          keys={{
            onKeyDown: (event) => {
              if (!stageRef.current?.keyDown(side, event.nativeEvent)) return;
              event.preventDefault();
              event.stopPropagation();
            },
            onKeyUp: (event) => {
              if (stageRef.current?.keyUp(side, event.key)) event.preventDefault();
            },
            onBlur: () => stageRef.current?.blur(side),
          }}
        >
          <select
            className="pw-photopick"
            aria-label={names[side]}
            title={tr("Look at another photo here")}
            value={pair[side]}
            onChange={(event) => {
              const next = Number(event.currentTarget.value);
              usePointsState.getState().openPair(next, pair[side === 0 ? 1 : 0]);
            }}
          >
            {project.images.map((photo, index) => (
              <option key={photo.id} value={photo.id} disabled={photo.id === pair[side ? 0 : 1]}>
                {tr("Photo {number}", { number: index + 1 })}
              </option>
            ))}
          </select>
        </PairSide>
      ))}
      <div className="pw-pairnote" role="status">
        {failed !== null ? (
          <p>
            {tr("Photo {number} cannot be read. Is its file still there?", {
              number: numbers[failed],
            })}
          </p>
        ) : missing !== null ? (
          <p>{tr("Now click the same detail in photo {number}.", { number: numbers[missing] })}</p>
        ) : null}
      </div>
    </div>
  );
}

type Handlers = Pick<
  React.DOMAttributes<HTMLDivElement>,
  | "onPointerDown"
  | "onPointerMove"
  | "onPointerUp"
  | "onPointerCancel"
  | "onPointerLeave"
  | "onContextMenu"
>;

function PairSide(props: {
  photo: Photo;
  number: number;
  /** Wants the largest picture there is. */
  sharpest: boolean;
  onElements: (elements: SideElements | null) => void;
  onSize: (size: Size) => void;
  onLoaded: (sharp: boolean) => void;
  onFailed: () => void;
  pointer: Handlers;
  keys: Pick<React.DOMAttributes<HTMLButtonElement>, "onKeyDown" | "onKeyUp" | "onBlur">;
  children: React.ReactNode;
}) {
  const tr = useTr();
  const { photo, number, sharpest } = props;
  const { path } = photo.image;
  const hintId = React.useId();
  const thumb = usePhotoThumb({ id: photo.id, path });
  const [preview, setPreview] = React.useState<string | null>(null);
  const stage = React.useRef<HTMLDivElement | null>(null);
  const holder = React.useRef<HTMLDivElement | null>(null);
  const picture = React.useRef<HTMLImageElement | null>(null);
  const marks = React.useRef<HTMLCanvasElement | null>(null);
  const loupe = React.useRef<HTMLCanvasElement | null>(null);
  const cursor = React.useRef<HTMLButtonElement | null>(null);
  const report = React.useRef(props);
  React.useLayoutEffect(() => {
    report.current = props;
  });
  React.useLayoutEffect(() => {
    report.current.onElements({
      stage: stage.current!,
      photo: holder.current!,
      picture: picture.current!,
      marks: marks.current!,
      loupe: loupe.current!,
      cursor: cursor.current!,
    });
  }, []);

  React.useEffect(() => {
    let active = true;
    void loadPhotoPreview(path, photo.id, sharpest ? SHARPEST_PX : undefined).then(
      async (image) => {
        if (!active) return;
        if (!image) {
          if (!sharpest) report.current.onFailed();
          return;
        }
        if (!sharpest) report.current.onSize({ width: image.width, height: image.height });
        // Decoded first, so that the picture never blinks.
        const decoded = new Image();
        decoded.src = image.url;
        await decoded.decode?.().catch(() => {});
        if (active) setPreview(image.url);
      },
    );
    return () => {
      active = false;
    };
  }, [path, photo.id, sharpest]);
  // The same picture as before does not load again.
  React.useEffect(() => {
    if (preview && picture.current?.complete) report.current.onLoaded(true);
  }, [preview]);

  return (
    <div className="pw-pairside">
      <div ref={stage} className="pw-pairstage" role="presentation" {...props.pointer}>
        <div ref={holder} className="pw-pairphoto">
          <img
            ref={picture}
            src={preview ?? thumb ?? undefined}
            data-sharp={preview ? "" : undefined}
            alt={tr("Photo {number}", { number })}
            draggable={false}
            onLoad={() => props.onLoaded(preview !== null)}
          />
        </div>
        <canvas ref={marks} aria-hidden="true" />
        <canvas ref={loupe} className="pw-loupe" hidden aria-hidden="true" />
        <button
          ref={cursor}
          type="button"
          className="pw-paircursor"
          aria-label={tr("Place in photo {number}", { number })}
          aria-describedby={hintId}
          {...props.keys}
        />
        <span id={hintId} className="pw-said">
          {tr(
            "The arrow keys move it. Enter sets a point here or chooses the one below. Hold Space to move that point.",
          )}
        </span>
      </div>
      {props.children}
    </div>
  );
}

/** The strip shows the two photos as selected, and a click there brings
 * another one to the stage. */
function useStripSelection(pair: [number, number]): void {
  const selected = useAppStore((state) => state.selectedImageIds);
  const setSelected = useAppStore((state) => state.setSelectedImageIds);
  const shown = React.useRef("");
  const key = pairKey(...pair);
  React.useEffect(() => {
    const ids = [...selected];
    if (shown.current === key) {
      if (ids.length === 2 && pairKey(ids[0], ids[1]) === key) return;
      if (ids.length === 2) {
        usePointsState.getState().openPair(ids[0], ids[1]);
        return;
      }
      if (ids.length === 1 && !pair.includes(ids[0])) {
        usePointsState.getState().openPair(pair[0], ids[0]);
        return;
      }
    }
    shown.current = key;
    setSelected(new Set(pair));
    // `key` stands for the pair.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, selected, setSelected]);
  React.useEffect(
    () => () => {
      // Back in the panorama nothing should be marked; other modes go on with
      // the two photos.
      if (usePictureState.getState().mode === "points") setSelected(new Set());
    },
    [setSelected],
  );
}

/** Delete removes the chosen point, wherever the focus is; only the strip and
 * text fields keep the key. */
function useDeleteKey(remove: () => boolean): void {
  const latest = React.useRef(remove);
  React.useLayoutEffect(() => {
    latest.current = remove;
  });
  React.useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Delete" && event.key !== "Backspace") return;
      if (event.metaKey || event.ctrlKey || event.altKey || event.defaultPrevented) return;
      const target = event.target instanceof Element ? event.target : null;
      if (target?.closest("input:not([type=range], [type=checkbox]), select, textarea")) return;
      if (target?.closest(".pt-window, .pw-photos, .pw-pointrows")) return;
      if (document.querySelector('[aria-modal="true"]') || !latest.current()) return;
      event.preventDefault();
      event.stopPropagation();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, []);
}
