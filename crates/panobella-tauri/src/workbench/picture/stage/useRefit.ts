/** Keeps the choice "Clean edges" or "Everything" true when the photos change:
 * after an alignment, after a photo is left out or used again, and after going
 * back to the automatic framing. The new crop belongs to that change and is
 * undone with it. */

import React from "react";
import { useAppStoreApi } from "../../../app/store";
import type { EditorFramePart } from "../../../app/types/editor";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import type { PeEngine } from "../../renderer/PeEngine";
import { type CropFit, usePictureState } from "../pictureState";
import type { StageIdle } from "./StageIdle";
import { currentFit, type Framing } from "./useFraming";

type Counts = { undo_len: number; redo_len: number };
type Pending = {
  fit: Exclude<CropFit, "free">;
  before: Counts;
  /** A new alignment may need another canvas; the first one comes with its own. */
  canvas: boolean;
};

export function useRefit(args: {
  engine: PeEngine | null;
  idle: StageIdle;
  framing: Framing;
  commits: EditorCommits;
  /** The photos have places. */
  placed: boolean;
}): {
  /** Call before a command that changes which photos are in the panorama. */
  expect: () => void;
  /** Call before a job that gives the photos new places. */
  expectAlign: () => void;
  /** The expected change did not come. */
  forget: () => void;
  /** Back to the level of an alignment, or to all of its framing. */
  automatic: (what: "horizon" | "all") => void;
} {
  const { engine, idle, framing, commits, placed } = args;
  const store = useAppStoreApi();
  const pending = React.useRef<Pending | null>(null);
  const now = React.useRef({ engine, placed });
  React.useEffect(() => {
    now.current = { engine, placed };
  }, [engine, placed]);

  const expect = React.useCallback(
    (canvas = false, wanted?: CropFit) => {
      const before = store.getState().projectState?.undo;
      const first = !now.current.placed;
      const fit = wanted ?? (first ? "all" : currentFit(now.current.engine));
      pending.current =
        before && fit !== "free"
          ? {
              fit,
              before: { undo_len: before.undo_len, redo_len: before.redo_len },
              canvas: canvas && !first,
            }
          : null;
    },
    [store],
  );

  // Export goes on with the crop that is on the screen.
  React.useEffect(
    () =>
      usePictureState.subscribe(({ run }, last) => {
        if (run.phase === last.run.phase) return;
        if (run.phase === "running" && run.reason !== "export") expect(true);
        else if (run.phase === "idle" && last.run.phase !== "settling") pending.current = null;
      }),
    [expect],
  );

  React.useEffect(
    () =>
      idle.subscribe((resting) => {
        const wanted = pending.current;
        if (!wanted || usePictureState.getState().run.phase !== "idle") return;
        const undo = store.getState().projectState?.undo;
        // Still the state before the change, or the photos are not known yet.
        if (!undo || resting.scene.drawable().length === 0) return;
        const steps = undo.undo_len - wanted.before.undo_len;
        if (steps === 0 && undo.redo_len === wanted.before.redo_len) return;
        if (steps === 1 && !resting.sizesKnown) return;
        pending.current = null;
        if (steps === 1) framing.refit(wanted.fit, wanted.canvas, wanted.before);
      }),
    [idle, framing, store],
  );

  const automatic = React.useCallback(
    (what: "horizon" | "all") => {
      const all: EditorFramePart[] = ["projection", "horizon", "crop"];
      const reframe: Parameters<EditorCommits["batch"]>[0][number] = [
        "editor_reframe",
        { parts: what === "all" ? all : ["horizon"] },
      ];
      const crop = now.current.engine?.cropOrCanvas;
      if (what === "all") {
        usePictureState.getState().setCropShape(null);
        usePictureState.getState().setEditingCrop(false);
        expect(false, "all");
      } else if (crop && currentFit(now.current.engine) === "free") {
        // A crop drawn by hand stays where it is, as with the sliders.
        const { x, y, width, height } = crop;
        void commits.batch([reframe, ["editor_set_crop_rect", { x, y, width, height }]]);
        return;
      } else expect();
      void commits.batch([reframe]).then((done) => {
        if (!done) pending.current = null;
      });
    },
    [commits, expect],
  );

  return {
    expect: React.useCallback(() => expect(), [expect]),
    expectAlign: React.useCallback(() => expect(true), [expect]),
    forget: React.useCallback(() => {
      pending.current = null;
    }, []),
    automatic,
  };
}
