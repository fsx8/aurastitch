import React from "react";
import { setCpEditorPreferences, useCpEditorPreferences } from "../../app/cpEditorPreferences";
import { useAppStore } from "../../app/store";
import type { CpListResponse, ProjectStateResponse } from "../../app/types";
import { useDialogs } from "../../components/dialogs/useDialogs";
import { useTr } from "../../i18n";
import { appInvoke, appPreviewImage, revokePreviewUrl, type PreviewImage } from "../../runtime";
import { cpColorIndex, cpPairNumbering } from "../cpColors";
import {
  ContrastIcon,
  CrosshairIcon,
  LinkIcon,
  RefreshIcon,
  ScissorsIcon,
  StarIcon,
  SunIcon,
} from "../icons";
import { usePictureState } from "../picture/pictureState";
import { PtButton } from "../widgets/PtButton";
import { PtDropdown } from "../widgets/PtDropdown";
import { fileNameOf, PtPreviewThumb } from "./PtPreviewThumb";

/**
 * Control Points editor: dual thumbnail
 * selectors (pair badges tinted when the pair has CPs), twin zoomable panes
 * over `load_image_preview` images with colored numbered CP chips +
 * crosshair markers + magnifier loupe, the right-hand "Num | Dist" list, and
 * the bottom tool row with the "CP type to add" dropdown.
 *
 * Line CP types (Straight / Horizontal / Vertical) ship **disabled with a
 * tooltip** (the engine has no line-CP solver semantics — mapping
 * them onto post-solve leveling would silently level the output instead).
 *
 * Display aids are view-only: auto-contrast / contrast are CSS filter
 * approximations and the EV slider is a brightness filter (they never touch
 * project data). The loupe defaults follow the CP Editor preferences
 * (31×31 source px at 3×, auto-contrast); the values live in
 * `cpEditorPreferences` for the E6 Preferences tab to bind.
 */

type ZoomMode = { scale: number | "fit"; x: number; y: number };

/** Preview frame plus the source-image dims CPs are stored in (backend
 * contract: control points are SOURCE pixels; the on-screen image is the
 * ≤1600px preview, so the two spaces differ for large photos). */
type SourceFrameState = {
  url: string;
  /** Preview pixel dims (what the <img> shows). */
  width: number;
  height: number;
  /** Source-image pixel dims (the CP coordinate space). */
  origWidth: number;
  origHeight: number;
};

const INITIAL_ZOOM: ZoomMode = { scale: "fit", x: 0, y: 0 };

function useSourceFrame(path: string | null, refreshEpoch: number) {
  const [frame, setFrame] = React.useState<SourceFrameState | null>(null);
  React.useEffect(() => {
    let canceled = false;
    let loaded: string | null = null;
    if (!path) {
      setFrame(null);
      return undefined;
    }
    appPreviewImage("load_image_preview", { path, max_dimension: 1600 })
      .then((result: PreviewImage) => {
        if (canceled) {
          revokePreviewUrl(result.url);
          return;
        }
        loaded = result.url;
        setFrame({
          url: result.url,
          width: Number(result.preview_width ?? 0),
          height: Number(result.preview_height ?? 0),
          // Source-image dims: control points are stored in SOURCE pixels
          // (backend contract, control_points.rs), which differ from the
          // preview's for images above the 1600px preview cap.
          origWidth: Number(result.original_width ?? result.preview_width ?? 0),
          origHeight: Number(result.original_height ?? result.preview_height ?? 0),
        });
      })
      .catch(() => {
        if (!canceled) setFrame(null);
      });
    return () => {
      canceled = true;
      if (loaded) revokePreviewUrl(loaded);
    };
  }, [path, refreshEpoch]);
  return frame;
}

/** Display filter for the view-only aids. */
function paneFilter(autoContrast: boolean, contrastBoost: boolean, ev: number): string | undefined {
  const parts: string[] = [];
  if (autoContrast) parts.push("contrast(1.3) saturate(1.08)");
  if (contrastBoost) parts.push("contrast(1.25)");
  if (ev !== 0) parts.push(`brightness(${(1 + ev / 10).toFixed(3)})`);
  return parts.length > 0 ? parts.join(" ") : undefined;
}

type CpPaneProps = {
  frame: SourceFrameState | null;
  /** Chips in this pane (source-image px coordinates + per-pair number). */
  chips: Array<{ num: number; x: number; y: number; colorIdx: number; index: number }>;
  zoom: ZoomMode;
  onZoomChange: (zoom: ZoomMode) => void;
  ev: number;
  autoContrast: boolean;
  contrastBoost: boolean;
  addActive: boolean;
  /** Pending first click (auto add off): a ghost marker in this pane,
   * expressed as a fraction of the image (applies to both panes). */
  pending: { x: number; y: number } | null;
  onPlace: (point: { x: number; y: number }) => void;
  loupeSizePx: number;
  loupeMagnification: number;
  ownPaneRef: React.MutableRefObject<HTMLDivElement | null>;
  /** Linked scrollbars: the parent syncs the sibling pane's scroll box. */
  onPaneScroll: (left: number, top: number) => void;
  testId: string;
};

function CpZoomPane({
  frame,
  chips,
  zoom,
  onZoomChange,
  ev,
  autoContrast,
  contrastBoost,
  addActive,
  pending,
  onPlace,
  loupeSizePx,
  loupeMagnification,
  ownPaneRef: boxRef,
  onPaneScroll,
  testId,
}: CpPaneProps) {
  const tr = useTr();
  // Cursor in client coordinates, image coordinates, and pane-box-relative
  // coordinates (the loupe anchor — measured at event time, never from a ref
  // during render).
  const [cursor, setCursor] = React.useState<{
    x: number;
    y: number;
    bx: number;
    by: number;
    px: number;
    py: number;
  } | null>(null);
  const dragRef = React.useRef<{
    startX: number;
    startY: number;
    scrollX: number;
    scrollY: number;
    moved: boolean;
  } | null>(null);

  // Fit scale derives from the box size (re-measured on resize).
  const [boxSize, setBoxSize] = React.useState<{ w: number; h: number }>({ w: 0, h: 0 });
  React.useEffect(() => {
    const el = boxRef.current;
    if (!el) return undefined;
    const measure = () => setBoxSize({ w: el.clientWidth, h: el.clientHeight });
    measure();
    // Same guard as the source-images table: jsdom has no ResizeObserver.
    if (typeof ResizeObserver === "undefined") return undefined;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [boxRef]);

  const fitScale =
    frame && boxSize.w > 0 && frame.width > 0
      ? Math.min(boxSize.w / frame.width, boxSize.h / frame.height)
      : 1;
  const scale = zoom.scale === "fit" ? fitScale : zoom.scale;
  const dispW = frame ? frame.width * scale : 0;
  const dispH = frame ? frame.height * scale : 0;
  // Mirrors for the non-passive wheel listener (assigned in an effect —
  // refs are not written during render; the listener reads them at event
  // time, after effects have run).
  const zoomRef = React.useRef(zoom);
  const fitScaleRef = React.useRef(fitScale);
  const dispWRef = React.useRef(dispW);
  const dispHRef = React.useRef(dispH);
  React.useEffect(() => {
    zoomRef.current = zoom;
    fitScaleRef.current = fitScale;
    dispWRef.current = dispW;
    dispHRef.current = dispH;
  });

  // Wheel zoom needs a non-passive native listener (React's onWheel is
  // passive on the document root, so preventDefault would warn and scroll).
  React.useEffect(() => {
    const box = boxRef.current;
    if (!box) return undefined;
    const onWheel = (event: WheelEvent) => {
      if (!frame) return;
      event.preventDefault();
      const current = zoomRef.current;
      const currentScale = current.scale === "fit" ? fitScaleRef.current : current.scale;
      const factor = event.deltaY < 0 ? 1.2 : 1 / 1.2;
      const nextScale = Math.min(12, Math.max(0.05, currentScale * factor));
      // Zoom about the cursor: keep the image point under the cursor fixed.
      const bounds = box.getBoundingClientRect();
      const cx = event.clientX - bounds.left + box.scrollLeft;
      const cy = event.clientY - bounds.top + box.scrollTop;
      const rx = cx - (dispWRef.current / 2 + current.x);
      const ry = cy - (dispHRef.current / 2 + current.y);
      const ratio = nextScale / currentScale;
      onZoomChange({
        scale: nextScale,
        x: current.x - rx * (ratio - 1),
        y: current.y - ry * (ratio - 1),
      });
    };
    box.addEventListener("wheel", onWheel, { passive: false });
    return () => box.removeEventListener("wheel", onWheel);
  }, [boxRef, frame, onZoomChange]);

  const toImagePx = (clientX: number, clientY: number): { x: number; y: number } | null => {
    const img = boxRef.current?.querySelector("img");
    if (!img || !frame) return null;
    const bounds = img.getBoundingClientRect();
    if (bounds.width <= 0 || bounds.height <= 0) return null;
    return {
      x: ((clientX - bounds.left) / bounds.width) * frame.width,
      y: ((clientY - bounds.top) / bounds.height) * frame.height,
    };
  };

  const onPointerDown = (event: React.PointerEvent) => {
    const box = boxRef.current;
    if (!box || !frame) return;
    dragRef.current = {
      startX: event.clientX,
      startY: event.clientY,
      scrollX: box.scrollLeft,
      scrollY: box.scrollTop,
      moved: false,
    };
  };

  const onPointerMove = (event: React.PointerEvent) => {
    const box = boxRef.current;
    if (!box || !frame) return;
    const drag = dragRef.current;
    if (drag) {
      const dx = event.clientX - drag.startX;
      const dy = event.clientY - drag.startY;
      if (Math.abs(dx) + Math.abs(dy) > 3) drag.moved = true;
      if (drag.moved) {
        box.scrollLeft = drag.scrollX - dx;
        box.scrollTop = drag.scrollY - dy;
        onPaneScroll(box.scrollLeft, box.scrollTop);
      }
      return;
    }
    const px = toImagePx(event.clientX, event.clientY);
    const bounds = box.getBoundingClientRect();
    if (px) {
      setCursor({
        x: event.clientX,
        y: event.clientY,
        bx: event.clientX - bounds.left,
        by: event.clientY - bounds.top,
        px: px.x,
        py: px.y,
      });
    }
  };

  const onPointerUp = (event: React.PointerEvent) => {
    const drag = dragRef.current;
    dragRef.current = null;
    if (!drag || drag.moved || !frame) return;
    const px = toImagePx(event.clientX, event.clientY);
    if (px && addActive) onPlace(px);
  };

  const loupeBox = loupeSizePx * loupeMagnification;
  const showLoupe = addActive && cursor != null && frame != null;
  const filter = paneFilter(autoContrast, contrastBoost, ev);

  return (
    <div
      ref={boxRef}
      className="pt-cp-pane"
      data-testid={testId}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerLeave={() => {
        dragRef.current = null;
        setCursor(null);
      }}
    >
      {frame ? (
        <div
          className="pt-cp-stage"
          style={{ width: dispW > 0 ? dispW : undefined, height: dispH > 0 ? dispH : undefined }}
        >
          <img src={frame.url} alt="" draggable={false} style={{ filter }} />
          {chips.map((chip) => (
            <span
              key={chip.index}
              className="pt-cp-anchor"
              style={{
                left: `${(chip.x / (frame.origWidth || frame.width)) * 100}%`,
                top: `${(chip.y / (frame.origHeight || frame.height)) * 100}%`,
              }}
            >
              <span className="pt-cp-cross" aria-hidden="true" />
              <span className="pt-cp-chip" data-cp-idx={chip.colorIdx}>
                {chip.num}
              </span>
            </span>
          ))}
          {pending ? (
            <span
              className="pt-cp-anchor pt-cp-pending"
              style={{
                left: `${pending.x * 100}%`,
                top: `${pending.y * 100}%`,
              }}
            >
              <span className="pt-cp-cross" aria-hidden="true" />
            </span>
          ) : null}
        </div>
      ) : (
        <div className="pt-cp-pane-empty">{tr("Loading image…")}</div>
      )}
      {showLoupe && cursor ? (
        <div
          className="pt-cp-loupe"
          data-testid="cp-loupe"
          style={{
            left: cursor.bx + 14,
            top: cursor.by + 14,
            width: loupeBox,
            height: loupeBox,
            backgroundImage: `url(${frame!.url})`,
            backgroundSize: `${frame!.width * loupeMagnification}px ${frame!.height * loupeMagnification}px`,
            backgroundPosition: `-${cursor.px * loupeMagnification - loupeBox / 2}px -${cursor.py * loupeMagnification - loupeBox / 2}px`,
            filter: autoContrast ? "contrast(1.3) saturate(1.08)" : undefined,
          }}
        >
          <span className="pt-cp-loupe-cross" aria-hidden="true" />
        </div>
      ) : null}
    </div>
  );
}

export function ControlPointsPanel() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const dialogs = useDialogs();
  const prefs = useCpEditorPreferences();

  const project = projectState?.project ?? null;
  const images = project?.images ?? [];

  const [asked] = React.useState(() => usePictureState.getState().pair);
  const [imageA, setImageA] = React.useState<number | null>(asked?.[0] ?? null);
  const [imageB, setImageB] = React.useState<number | null>(asked?.[1] ?? null);
  const imagesKey = images.map((img) => img.id).join(",");
  React.useEffect(() => {
    if (images.length >= 2) {
      setImageA((prev) =>
        prev != null && images.some((img) => img.id === prev) ? prev : images[0]!.id,
      );
      setImageB((prev) =>
        prev != null && images.some((img) => img.id === prev) ? prev : images[1]!.id,
      );
    }
    // `imagesKey` encodes the identity that matters here.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [imagesKey]);

  const [cpData, setCpData] = React.useState<CpListResponse | null>(null);
  const [dataEpoch, setDataEpoch] = React.useState(0);
  const [frameEpoch, setFrameEpoch] = React.useState(0);

  React.useEffect(() => {
    let canceled = false;
    appInvoke<CpListResponse>("cp_list", {})
      .then((response) => {
        if (!canceled) setCpData(response);
      })
      .catch(() => {
        if (!canceled) setCpData({ points: [], solution_available: false });
      });
    return () => {
      canceled = true;
    };
  }, [projectState, dataEpoch]);

  const [zoomA, setZoomA] = React.useState<ZoomMode>(INITIAL_ZOOM);
  const [zoomB, setZoomB] = React.useState<ZoomMode>(INITIAL_ZOOM);
  const [ev, setEv] = React.useState(0);
  const [autoA, setAutoA] = React.useState(prefs.auto_contrast);
  const [autoB, setAutoB] = React.useState(prefs.auto_contrast);
  const [boostA, setBoostA] = React.useState(false);
  const [boostB, setBoostB] = React.useState(false);
  const [addTool, setAddTool] = React.useState(true);
  const [pending, setPending] = React.useState<{ x: number; y: number } | null>(null);
  const [listCollapsed, setListCollapsed] = React.useState(false);
  const [sortKey, setSortKey] = React.useState<"num" | "dist">("num");
  const [sortDesc, setSortDesc] = React.useState(true);

  const paneARef = React.useRef<HTMLDivElement | null>(null);
  const paneBRef = React.useRef<HTMLDivElement | null>(null);
  /** Linked scrollbars (Control Points menu pref): the panes report their
   * scroll position and the owner mirrors it onto the sibling. */
  const syncPaneBScroll = React.useCallback((left: number, top: number) => {
    const other = paneBRef.current;
    if (other) {
      other.scrollLeft = left;
      other.scrollTop = top;
    }
  }, []);
  const syncPaneAScroll = React.useCallback((left: number, top: number) => {
    const other = paneARef.current;
    if (other) {
      other.scrollLeft = left;
      other.scrollTop = top;
    }
  }, []);

  const refreshCpData = React.useCallback(async () => {
    try {
      setCpData(await appInvoke<CpListResponse>("cp_list", {}));
    } catch {
      // Keep the previous data; the refresh button covers retries.
    }
  }, []);

  const frameA = useSourceFrame(
    images.find((img) => img.id === imageA)?.image.path ?? null,
    frameEpoch,
  );
  const frameB = useSourceFrame(
    images.find((img) => img.id === imageB)?.image.path ?? null,
    frameEpoch,
  );

  if (!project || images.length === 0) {
    return <div className="pt-panel-empty">{tr("No images: add source images first.")}</div>;
  }
  if (images.length < 2) {
    return (
      <div className="pt-panel-empty">
        {tr("Control points link two images: add at least two.")}
      </div>
    );
  }

  const allEntries = cpData?.points ?? [];
  const pairEntries = allEntries
    .map((entry, position) => ({ entry, position }))
    .filter(
      ({ entry }) =>
        (entry.image_i === imageA && entry.image_j === imageB) ||
        (entry.image_i === imageB && entry.image_j === imageA),
    );
  const pairNums = cpPairNumbering(
    allEntries.map((entry) => ({ image_i: entry.image_i, image_j: entry.image_j })),
  );

  /** Whether a CP exists for the (unordered) image pair. */
  const pairHasCp = (a: number, b: number) =>
    allEntries.some(
      (entry) =>
        (entry.image_i === a && entry.image_j === b) ||
        (entry.image_i === b && entry.image_j === a),
    );

  const sortedPair = [...pairEntries];
  if (sortKey === "num") {
    sortedPair.sort((a, b) =>
      sortDesc
        ? pairNums[b.position] - pairNums[a.position]
        : pairNums[a.position] - pairNums[b.position],
    );
  } else {
    sortedPair.sort((a, b) => {
      const av = a.entry.error_px ?? Number.POSITIVE_INFINITY;
      const bv = b.entry.error_px ?? Number.POSITIVE_INFINITY;
      return sortDesc ? bv - av : av - bv;
    });
  }

  const commitAdd = async (fi: { x: number; y: number }, fj: { x: number; y: number }) => {
    if (imageA == null || imageB == null) return;
    if (!frameA || !frameB || frameA.width === 0 || frameB.width === 0) return;
    setError(null);
    try {
      // CPs are stored in SOURCE-image pixels (backend contract), not the
      // preview's downscaled space — scale by the original dims.
      const toPx = (fraction: { x: number; y: number }, frame: SourceFrameState) => [
        Math.round(fraction.x * (frame.origWidth || frame.width) * 10) / 10,
        Math.round(fraction.y * (frame.origHeight || frame.height) * 10) / 10,
      ];
      const next = await appInvoke<ProjectStateResponse>("cp_add", {
        image_i: imageA,
        image_j: imageB,
        point_i: toPx(fi, frameA),
        point_j: toPx(fj, frameB),
      });
      applyProjectState(next);
      await refreshCpData();
      if (prefs.auto_jump) {
        // Auto jump: advance the B image to the next one that has no CP with
        // A yet (wrapping), so the add flow keeps going pair by pair.
        const others = images.filter((img) => img.id !== imageA).map((img) => img.id);
        const currentIdx = Math.max(0, others.indexOf(imageB));
        for (let step = 1; step <= others.length; step += 1) {
          const candidate = others[(currentIdx + step) % others.length];
          if (candidate !== undefined && !pairHasCp(imageA, candidate)) {
            setImageB(candidate);
            setZoomB(INITIAL_ZOOM);
            break;
          }
        }
      }
    } catch (error) {
      setError(String(error));
    }
  };

  const onPlace = (side: "i" | "j", px: { x: number; y: number }) => {
    if (!addTool) return;
    const frame = side === "i" ? frameA : frameB;
    if (!frame || frame.width === 0 || frame.height === 0) return;
    const fraction = { x: px.x / frame.width, y: px.y / frame.height };
    if (prefs.auto_add) {
      // Auto add: one click places both ends (same relative spot — the
      // documented approximation; refine by deleting and re-adding).
      void commitAdd(fraction, fraction);
      return;
    }
    if (!pending) {
      setPending(fraction);
      return;
    }
    const first = pending;
    setPending(null);
    void commitAdd(side === "i" ? first : fraction, side === "i" ? fraction : first);
  };

  const deleteCp = async (cpIndex: number) => {
    setError(null);
    try {
      const next = await appInvoke<ProjectStateResponse>("cp_delete", { cp_index: cpIndex });
      applyProjectState(next);
      await refreshCpData();
    } catch (error) {
      setError(String(error));
    }
  };

  // Cleanup non-adjacent control points (core
  // `ObservationsGraph::cleanup_non_adjacent` via `cp_cleanup_non_adjacent`):
  // a small dialog takes the two optional distance limits (CLI `cleanup`
  // defaults: unset = off), then the result lands on the status line.
  const cleanupNonAdjacent = async () => {
    const values = await dialogs.form({
      title: tr("Cleanup non-adjacent control points"),
      description: tr(
        "Removes control points that connect images beyond either limit (computed over the project's observations graph). Leave a field empty to skip that limit.",
      ),
      fields: [
        {
          id: "max_index_distance",
          label: tr("Max image index distance"),
          type: "number",
          min: 0,
          step: 1,
          placeholder: tr("no limit"),
        },
        {
          id: "max_graph_distance",
          label: tr("Max match graph distance"),
          type: "number",
          min: 0,
          step: 1,
          placeholder: tr("no limit"),
        },
      ],
      validate: (current) =>
        current.max_index_distance.trim() === "" && current.max_graph_distance.trim() === ""
          ? { formError: tr("Set at least one limit.") }
          : null,
      confirmText: tr("Cleanup"),
      cancelText: tr("Cancel"),
    });
    if (!values) return;
    const toLimit = (raw: string | undefined) => {
      const text = (raw ?? "").trim();
      if (text === "") return null;
      const parsed = Number(text);
      return Number.isFinite(parsed) && parsed >= 0 ? Math.floor(parsed) : null;
    };
    setError(null);
    try {
      const result = await appInvoke<{
        removed: number;
        before: number;
        after: number;
        state: ProjectStateResponse;
      }>("cp_cleanup_non_adjacent", {
        max_index_distance: toLimit(values.max_index_distance),
        max_graph_distance: toLimit(values.max_graph_distance),
      });
      applyProjectState(result.state);
      await refreshCpData();
      setError(
        tr("Cleanup removed {count} control points ({before} → {after}).", {
          count: result.removed,
          before: result.before,
          after: result.after,
        }),
      );
    } catch (error) {
      setError(String(error));
    }
  };

  const lineCpTooltip = tr(
    "Line control points have no solver semantics yet — enabling them would silently level the output instead of constraining the solve.",
  );

  const chipsFor = (side: "i" | "j") =>
    pairEntries.map(({ entry, position }) => ({
      num: pairNums[position],
      x: side === "i" ? entry.point_i[0] : entry.point_j[0],
      y: side === "i" ? entry.point_i[1] : entry.point_j[1],
      colorIdx: cpColorIndex(
        Math.min(entry.image_i, entry.image_j),
        Math.max(entry.image_i, entry.image_j),
        pairNums[position],
      ),
      index: entry.index,
    }));

  const formatDist = (errorPx: number | null) => (errorPx == null ? "—" : errorPx.toFixed(1));

  const thumbBadgeTinted = (row: "a" | "b", imageId: number) => {
    if (imageA == null || imageB == null) return false;
    return row === "b" ? pairHasCp(imageA, imageId) : pairHasCp(imageId, imageB);
  };

  const renderThumbRow = (row: "a" | "b") => {
    const selected = row === "a" ? imageA : imageB;
    return (
      <div className="pt-cp-thumbs" data-testid={`cp-thumbs-${row}`}>
        {images.map((image, index) => (
          <button
            key={image.id}
            type="button"
            className={
              selected === image.id ? "pt-assistant-thumb pt-cp-thumb-active" : "pt-assistant-thumb"
            }
            title={fileNameOf(image.image.path)}
            onClick={() => {
              if (row === "a") {
                setImageA(image.id);
                setZoomA(INITIAL_ZOOM);
              } else {
                setImageB(image.id);
                setZoomB(INITIAL_ZOOM);
              }
            }}
          >
            <PtPreviewThumb
              imageId={image.id}
              path={image.image.path}
              maxDimension={64}
              alt={fileNameOf(image.image.path)}
            />
            <span
              className={
                thumbBadgeTinted(row, image.id)
                  ? "pt-cp-thumb-badge pt-cp-badge-cp"
                  : "pt-cp-thumb-badge"
              }
              data-testid={`cp-badge-${row}-${image.id}`}
            >
              {index + 1}
            </span>
          </button>
        ))}
      </div>
    );
  };

  return (
    <div className="pt-cp" data-testid="control-points-panel">
      <div className="pt-cp-selectors">
        {renderThumbRow("a")}
        {renderThumbRow("b")}
      </div>

      <div className="pt-cp-main">
        <CpZoomPane
          frame={frameA}
          chips={chipsFor("i")}
          zoom={zoomA}
          onZoomChange={setZoomA}
          ev={ev}
          autoContrast={autoA}
          contrastBoost={boostA}
          addActive={addTool}
          pending={pending}
          onPlace={(px) => onPlace("i", px)}
          loupeSizePx={prefs.loupe_size_px}
          loupeMagnification={prefs.loupe_magnification}
          ownPaneRef={paneARef}
          onPaneScroll={syncPaneBScroll}
          testId="cp-pane-a"
        />
        <CpZoomPane
          frame={frameB}
          chips={chipsFor("j")}
          zoom={zoomB}
          onZoomChange={setZoomB}
          ev={ev}
          autoContrast={autoB}
          contrastBoost={boostB}
          addActive={addTool}
          pending={pending}
          onPlace={(px) => onPlace("j", px)}
          loupeSizePx={prefs.loupe_size_px}
          loupeMagnification={prefs.loupe_magnification}
          ownPaneRef={paneBRef}
          onPaneScroll={syncPaneAScroll}
          testId="cp-pane-b"
        />

        <div
          className={listCollapsed ? "pt-cp-list pt-cp-list-collapsed" : "pt-cp-list"}
          data-testid="cp-list"
        >
          <div className="pt-cp-list-head">
            <button
              type="button"
              className="pt-cp-sort"
              onClick={() => {
                if (sortKey === "num") setSortDesc(!sortDesc);
                else {
                  setSortKey("num");
                  setSortDesc(true);
                }
              }}
              title={tr("Sort by number")}
            >
              {tr("Num")} {sortKey === "num" ? (sortDesc ? "▾" : "▴") : ""}
            </button>
            <button
              type="button"
              className="pt-cp-sort"
              onClick={() => {
                if (sortKey === "dist") setSortDesc(!sortDesc);
                else {
                  setSortKey("dist");
                  setSortDesc(true);
                }
              }}
              title={tr("Sort by distance")}
            >
              {tr("Dist")} {sortKey === "dist" ? (sortDesc ? "▾" : "▴") : ""}
            </button>
            <button
              type="button"
              className="pt-cp-collapse"
              aria-expanded={!listCollapsed}
              aria-label={listCollapsed ? tr("Expand point list") : tr("Collapse point list")}
              onClick={() => setListCollapsed(!listCollapsed)}
            >
              {listCollapsed ? "◂" : "▸"}
            </button>
          </div>
          {!listCollapsed ? (
            <div className="pt-cp-list-body">
              {sortedPair.length === 0 ? (
                <div className="pt-cp-list-empty">
                  {tr(
                    "No control points on this pair yet — generate some (Control Points ▸ Generate Control Points) or click matching spots in both panes.",
                  )}
                </div>
              ) : (
                sortedPair.map(({ entry, position }) => (
                  <div
                    key={entry.index}
                    className="pt-cp-list-row"
                    data-testid={`cp-row-${entry.index}`}
                  >
                    <span
                      className="pt-cp-chip"
                      data-cp-idx={cpColorIndex(
                        Math.min(entry.image_i, entry.image_j),
                        Math.max(entry.image_i, entry.image_j),
                        pairNums[position],
                      )}
                    >
                      {pairNums[position]}
                    </span>
                    <span className="pt-cp-list-dist">{formatDist(entry.error_px)}</span>
                    <button
                      type="button"
                      className="pt-cp-list-delete"
                      aria-label={tr("Delete control point {num}", { num: pairNums[position] })}
                      title={tr("Delete control point {num}", { num: pairNums[position] })}
                      onClick={() => void deleteCp(entry.index)}
                    >
                      ✕
                    </button>
                  </div>
                ))
              )}
            </div>
          ) : null}
        </div>
      </div>

      <div className="pt-cp-bottom">
        <PtButton
          ariaLabel={tr("Refresh images")}
          title={tr("Refresh images")}
          onClick={() => {
            setFrameEpoch((e) => e + 1);
            setDataEpoch((e) => e + 1);
          }}
        >
          <RefreshIcon size={14} />
        </PtButton>
        <PtButton
          className={autoA ? "pt-cp-toggle-active" : undefined}
          ariaLabel={tr("Auto contrast (left)")}
          title={tr("View-only auto contrast for the left pane (display approximation).")}
          onClick={() => setAutoA(!autoA)}
        >
          A
        </PtButton>
        <PtButton
          className={boostA ? "pt-cp-toggle-active" : undefined}
          ariaLabel={tr("Contrast (left)")}
          title={tr("View-only contrast boost for the left pane.")}
          onClick={() => setBoostA(!boostA)}
        >
          C
        </PtButton>
        <div className="pt-cp-bottom-spacer" />
        <PtDropdown
          value={zoomA.scale === "fit" ? "fit" : "100"}
          options={[
            { value: "fit", label: tr("Fit") },
            { value: "100", label: "100%" },
          ]}
          onChange={(value) => setZoomA(value === "fit" ? INITIAL_ZOOM : { scale: 1, x: 0, y: 0 })}
          title={tr("Zoom")}
        />
        <PtButton onClick={() => setZoomA({ scale: 1, x: 0, y: 0 })} title="100%">
          100%
        </PtButton>
        <PtButton onClick={() => setZoomA(INITIAL_ZOOM)} title={tr("Fit")}>
          {tr("Fit")}
        </PtButton>
        <div className="pt-cp-bottom-spacer" />
        <span className="pt-cp-ev-label">
          <SunIcon size={14} />
        </span>
        <input
          type="range"
          min={-50}
          max={50}
          value={ev}
          aria-label={tr("View brightness")}
          title={tr("View-only brightness (does not affect the project).")}
          onChange={(event) => setEv(Number(event.target.value))}
        />
        <span className="pt-cp-ev-value">{ev / 10} EV</span>
        <div className="pt-cp-bottom-spacer" />
        <PtButton
          className={autoB ? "pt-cp-toggle-active" : undefined}
          ariaLabel={tr("Auto contrast (right)")}
          title={tr("View-only auto contrast for the right pane (display approximation).")}
          onClick={() => setAutoB(!autoB)}
        >
          A
        </PtButton>
        <PtButton
          className={boostB ? "pt-cp-toggle-active" : undefined}
          ariaLabel={tr("Contrast (right)")}
          title={tr("View-only contrast boost for the right pane.")}
          onClick={() => setBoostB(!boostB)}
        >
          C
        </PtButton>
      </div>

      <div className="pt-cp-tools">
        <button
          type="button"
          className={addTool ? "pt-cp-tool pt-cp-tool-active" : "pt-cp-tool"}
          aria-pressed={addTool}
          title={tr("Add control point: click matching spots in both panes.")}
          onClick={() => setAddTool(!addTool)}
          data-testid="cp-tool-add"
        >
          <CrosshairIcon size={14} />
        </button>
        <button type="button" className="pt-cp-tool" disabled title={lineCpTooltip}>
          <StarIcon size={14} />
        </button>
        <button type="button" className="pt-cp-tool" disabled title={lineCpTooltip}>
          <LinkIcon size={14} />
        </button>
        <button
          type="button"
          className="pt-cp-tool"
          aria-label={tr("Cleanup non-adjacent control points")}
          title={tr(
            "Cleanup: remove control points between images that are too far apart (index or match-graph distance).",
          )}
          onClick={() => void cleanupNonAdjacent()}
          data-testid="cp-tool-cleanup"
        >
          <ScissorsIcon size={14} />
        </button>
        <button
          type="button"
          className={prefs.auto_contrast ? "pt-cp-tool pt-cp-tool-active" : "pt-cp-tool"}
          aria-pressed={prefs.auto_contrast}
          title={tr("Toggle auto contrast in both panes (the Control Points menu default).")}
          onClick={() => {
            const next = !prefs.auto_contrast;
            setAutoA(next);
            setAutoB(next);
            setCpEditorPreferences({ auto_contrast: next });
          }}
          data-testid="cp-tool-contrast"
        >
          <ContrastIcon size={14} />
        </button>
        <span className="pt-cp-type-label">{tr("CP type to add:")}</span>
        <select
          className="pt-input pt-cp-type-select"
          value="normal"
          title={lineCpTooltip}
          onChange={() => {}}
          data-testid="cp-type-select"
          aria-label={tr("CP type to add")}
        >
          <option value="normal">{tr("Normal")}</option>
          <option value="straight" disabled title={lineCpTooltip}>
            {tr("Straight")}
          </option>
          <option value="horizontal" disabled title={lineCpTooltip}>
            {tr("Horizontal")}
          </option>
          <option value="vertical" disabled title={lineCpTooltip}>
            {tr("Vertical")}
          </option>
        </select>
        {!cpData?.solution_available ? (
          <span
            className="pt-cp-nosolution"
            title={tr(
              "No camera solution: distances are unavailable until the project is aligned.",
            )}
          >
            {tr("Distances: align first")}
          </span>
        ) : null}
      </div>
    </div>
  );
}
