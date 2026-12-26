/**
 * PE range sliders must coalesce a
 * pointer/keyboard gesture into ONE backend commit.
 *
 * Per-tick commits (`onChange` fires on every input step) pushed one full
 * project clone into the 50-entry undo history per tick — one Temperature
 * drag wiped the entire undo stack and cost an IPC round trip + PE resync
 * per step. The Exposure panel avoids this with drafts; this hook brings the
 * same discipline to every PE range slider:
 *
 *  - a pointer drag (pointerdown → pointerup) is ONE gesture: the slider
 *    keeps a local draft, the backend sees one commit at gesture end;
 *  - keyboard auto-repeats within one key hold coalesce the same way (first
 *    keydown opens the gesture, `keyup` commits once);
 *  - Escape cancels: the pre-drag value is restored, nothing is committed;
 *  - blur mid-gesture and unmount mid-gesture commit the final value (never
 *    losing it) — exactly one backend edit either way;
 *  - a no-op gesture (the value returns to its starting point) commits
 *    nothing;
 *  - commits are serialized app-wide (module-level chain) so overlapping
 *    gestures cannot interleave read-modify-write IPC.
 *
 * The numeric-field fixes in `PtNumberField` (commit-on-edit-only) are
 * orthogonal and untouched: number fields commit once per edit as before.
 */

import React from "react";

/** The result of one coalesced commit. `false` = the backend rejected it (the
 * section has already surfaced the error); the local draft reverts. */
export type CoalescedCommit = (value: number) => Promise<boolean> | boolean;

export type CoalescedSlider = {
  /** The in-gesture / in-flight-commit draft; null = show the committed value. */
  draft: number | null;
  /** Props to spread on the `<input type="range">`. */
  sliderProps: {
    value: number;
    onChange: (event: React.ChangeEvent<HTMLInputElement>) => void;
    onPointerDown: (event: React.PointerEvent<HTMLInputElement>) => void;
    onPointerUp: (event: React.PointerEvent<HTMLInputElement>) => void;
    onPointerCancel: (event: React.PointerEvent<HTMLInputElement>) => void;
    onKeyDown: (event: React.KeyboardEvent<HTMLInputElement>) => void;
    onKeyUp: (event: React.KeyboardEvent<HTMLInputElement>) => void;
    onBlur: (event: React.FocusEvent<HTMLInputElement>) => void;
  };
};

/** Keys that move a range slider (each keydown may be an auto-repeat tick). */
const SLIDER_KEYS = new Set([
  "ArrowUp",
  "ArrowDown",
  "ArrowLeft",
  "ArrowRight",
  "Home",
  "End",
  "PageUp",
  "PageDown",
]);

/**
 * Module-level commit chain: gestures ended back-to-back (or on two sliders
 * at once) commit strictly in order, so each read-modify-write IPC sees the
 * previous gesture's applied project state.
 */
let commitChain: Promise<unknown> = Promise.resolve();
/** > 0 while a chain task's synchronous call window is open (see the
 * re-entrancy branch of `enqueueCoalescedCommit`). */
let chainTaskDepth = 0;

/**
 * Photometric read-modify-write race: run `task` on the SAME
 * serialized chain the coalesced sliders commit on, so direct photometric
 * edits (checkboxes, number fields, dropdowns) and delayed gesture commits
 * cannot interleave stale read-modify-write snapshots — each queued task
 * executes strictly after the previous one's IPC round trip finished.
 *
 * Resolves with the task's result; rejections propagate to the caller. The
 * chain itself always stays resolved: a failed task never blocks the next
 * one.
 */
export function enqueueCoalescedCommit<T>(task: () => Promise<T>): Promise<T> {
  // Re-entrancy: a coalesced slider commit itself routes its photometric
  // patch through this helper (usePhotometricPatch), so it is called
  // SYNCHRONOUSLY inside a running chain task. Running it inline is still
  // correctly serialized — it is already strictly behind every earlier
  // task, and anything enqueued while it is in flight chains behind the
  // outer task — whereas appending it to the chain would deadlock (the
  // outer task would wait on a task queued behind itself).
  if (chainTaskDepth > 0) {
    chainTaskDepth += 1;
    try {
      return Promise.resolve(task());
    } finally {
      chainTaskDepth -= 1;
    }
  }
  const run = commitChain.then(() => {
    chainTaskDepth += 1;
    try {
      return task();
    } finally {
      chainTaskDepth -= 1;
    }
  });
  commitChain = run.then(
    () => undefined,
    () => undefined
  );
  return run;
}

export function useCoalescedSlider(options: {
  /** The committed value the slider edits (project state). */
  value: number;
  /** ONE backend commit per gesture. */
  commit: CoalescedCommit;
  /** Optional per-tick preview of the draft value (null on settle). The WB /
   * tonemap sections map this onto the live photometric preview overlay. */
  onDraftPreview?: (value: number | null) => void;
}): CoalescedSlider {
  const { value, commit, onDraftPreview } = options;
  const [draft, setDraft] = React.useState<number | null>(null);
  // Gesture: which input modality opened it (null = none).
  const gestureRef = React.useRef<"pointer" | "keyboard" | null>(null);
  // The value the gesture started from (no-op detection / Escape restore).
  const startValueRef = React.useRef<number>(value);
  // The latest draft (event handlers + unmount cleanup read the ref, not the
  // possibly-stale state).
  const draftRef = React.useRef<number | null>(null);
  const valueRef = React.useRef(value);
  const commitRef = React.useRef(commit);
  const previewRef = React.useRef(onDraftPreview);

  React.useEffect(() => {
    valueRef.current = value;
    commitRef.current = commit;
    previewRef.current = onDraftPreview;
  });

  const setDraftState = React.useCallback((next: number | null) => {
    draftRef.current = next;
    setDraft(next);
  }, []);

  // The gesture-end handler, reachable from the window fallback listeners.
  const endGestureRef = React.useRef<() => void>(() => {});

  /** Detach the window-level pointer guards (gesture closed or unmounted). */
  const detachPointerGuards = React.useCallback(() => {
    if (window.PointerEvent) {
      window.removeEventListener("pointerup", endGestureRef.current);
      window.removeEventListener("pointercancel", endGestureRef.current);
    }
  }, []);

  const endGesture = React.useCallback(() => {
    const gesture = gestureRef.current;
    gestureRef.current = null;
    detachPointerGuards();
    if (!gesture) return;
    const final = draftRef.current;
    if (final === null || final === startValueRef.current) {
      // No-op gesture (no ticks, or the value returned to its start): no
      // backend call at all.
      setDraftState(null);
      previewRef.current?.(null);
      return;
    }
    const committed = final;
    // Keep the draft (slider + live preview) until the commit resolves so
    // the value never flickers back to the pre-drag state mid-round-trip.
    const settle = () => {
      // A new gesture may have started while this commit was in flight —
      // its draft owns the display now; only clear when idle.
      if (gestureRef.current !== null) return;
      // Success: the section's commit callback already applied the returned
      // project state, so the committed value shows next. Failure (false,
      // already reported by the section): revert.
      setDraftState(null);
      previewRef.current?.(null);
    };
    enqueueCoalescedCommit(() => Promise.resolve(commitRef.current(committed))).then(settle, settle);
  }, [detachPointerGuards, setDraftState]);

  React.useEffect(() => {
    endGestureRef.current = endGesture;
  }, [endGesture]);

  /** Escape: discard the draft, restore the pre-drag value, no commit. */
  const cancelGesture = React.useCallback(() => {
    if (!gestureRef.current) return;
    gestureRef.current = null;
    detachPointerGuards();
    setDraftState(null);
    previewRef.current?.(null);
  }, [detachPointerGuards, setDraftState]);

  const beginGesture = React.useCallback(
    (kind: "pointer" | "keyboard") => {
      if (gestureRef.current) return;
      gestureRef.current = kind;
      startValueRef.current = draftRef.current ?? valueRef.current;
      if (kind === "pointer" && window.PointerEvent) {
        // Interruption fallback: a pointer released outside the input (or a
        // canceled drag) must still close the gesture.
        window.addEventListener("pointerup", endGestureRef.current);
        window.addEventListener("pointercancel", endGestureRef.current);
      }
    },
    []
  );

  const tick = React.useCallback(
    (next: number) => {
      if (!gestureRef.current) {
        // No pointer/keyboard gesture is active: this change is programmatic
        // or accessibility-driven (no gesture end will follow). Commit
        // directly — one IPC per such change, the pre-coalescing behavior.
        const committed = next;
        enqueueCoalescedCommit(() => Promise.resolve(commitRef.current(committed)))
          .then((ok) => {
            // A failed direct commit (false — the
            // section already surfaced the error, same as gesture commits)
            // must not leave a stale in-flight draft visible: revert to the
            // last committed value through the same settle semantics. A
            // gesture started meanwhile owns the display instead.
            if (ok === false && gestureRef.current === null && draftRef.current !== null) {
              setDraftState(null);
              previewRef.current?.(null);
            }
          })
          .catch(() => {});
        return;
      }
      setDraftState(next);
      previewRef.current?.(next);
    },
    [setDraftState]
  );

  // Unmount mid-gesture: commit the final value (never lose it). The cleanup
  // reads the refs, so it always sees the latest draft/commit.
  React.useEffect(() => {
    return () => {
      detachPointerGuards();
      if (!gestureRef.current) return;
      const final = draftRef.current;
      gestureRef.current = null;
      if (final === null || final === startValueRef.current) return;
      enqueueCoalescedCommit(() => Promise.resolve(commitRef.current(final)))
        .then((ok) => {
          // On failure (false — the section already
          // surfaced the error) revert the draft ref too, so a remount can
          // never inherit a phantom in-flight value. No setState here — the
          // component is gone; this stays best-effort.
          if (ok === false) draftRef.current = null;
        })
        .catch(() => {});
    };
  }, [detachPointerGuards]);

  return {
    draft,
    sliderProps: {
      value: draft ?? value,
      onChange: (event) => tick(Number(event.target.value)),
      onPointerDown: () => beginGesture("pointer"),
      onPointerUp: () => endGesture(),
      onPointerCancel: () => endGesture(),
      onKeyDown: (event) => {
        if (event.key === "Escape") {
          cancelGesture();
          return;
        }
        if (!SLIDER_KEYS.has(event.key)) return;
        if (!event.repeat) beginGesture("keyboard");
        // Auto-repeats tick through onChange below; nothing else to do here.
      },
      onKeyUp: (event) => {
        if (!SLIDER_KEYS.has(event.key)) return;
        if (gestureRef.current === "keyboard") endGesture();
      },
      onBlur: () => {
        // Blur mid-drag (or mid-keyboard-gesture): commit the final value.
        if (gestureRef.current) endGesture();
      },
    },
  };
}
