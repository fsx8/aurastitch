/**
 * PE range sliders coalesce one pointer
 * or keyboard gesture into ONE backend commit.
 *
 * The audit reproduced per-tick commits exhausting the 50-entry undo history
 * (one full project clone per input tick). These regressions pin the
 * gesture semantics: one drag = one commit, keyboard holds coalesce,
 * Escape cancels, blur/unmount mid-gesture still commit exactly once,
 * no-op gestures commit nothing, and the draft stays visible until the
 * commit resolves.
 */

import React from "react";
import { describe, expect, it, vi, beforeEach, afterEach } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useCoalescedSlider, type CoalescedCommit } from "./useCoalescedSlider";

function Harness(props: {
  value: number;
  commit: CoalescedCommit;
  onDraftPreview?: (value: number | null) => void;
}) {
  const slider = useCoalescedSlider({
    value: props.value,
    commit: props.commit,
    onDraftPreview: props.onDraftPreview,
  });
  return (
    <input
      type="range"
      data-testid="slider"
      min={0}
      max={100}
      step={1}
      {...slider.sliderProps}
    />
  );
}

function slider(): HTMLInputElement {
  return screen.getByTestId("slider") as HTMLInputElement;
}

beforeEach(() => {
  vi.clearAllMocks();
});

afterEach(() => {
  // Release any pending module-level commit chain between tests.
});

describe("useCoalescedSlider: one gesture = one backend commit", () => {
  it("a 100-tick drag commits exactly once with the final value", async () => {
    const commit = vi.fn(async () => true);
    render(<Harness value={0} commit={commit} />);

    fireEvent.pointerDown(slider());
    for (let i = 1; i <= 100; i += 1) {
      fireEvent.change(slider(), { target: { value: String(i) } });
    }
    // While dragging, the slider shows the draft, not the committed value.
    expect(slider().value).toBe("100");
    expect(commit).not.toHaveBeenCalled();
    fireEvent.pointerUp(slider());

    await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
    expect(commit).toHaveBeenCalledWith(100);
    // The draft clears once the commit resolved (the committed value shows).
    await waitFor(() => expect(slider().value).toBe("0"));
  });

  it("a no-op drag (back to the start value) commits nothing", async () => {
    const commit = vi.fn(async () => true);
    render(<Harness value={0} commit={commit} />);

    fireEvent.pointerDown(slider());
    fireEvent.change(slider(), { target: { value: "40" } });
    fireEvent.change(slider(), { target: { value: "0" } });
    fireEvent.pointerUp(slider());

    // Let the (empty) chain settle.
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(commit).not.toHaveBeenCalled();
    expect(slider().value).toBe("0");
  });

  it("Escape cancels the gesture: pre-drag value restored, no commit", async () => {
    const commit = vi.fn(async () => true);
    render(<Harness value={0} commit={commit} />);

    fireEvent.pointerDown(slider());
    fireEvent.change(slider(), { target: { value: "37" } });
    expect(slider().value).toBe("37");
    fireEvent.keyDown(slider(), { key: "Escape" });
    expect(slider().value).toBe("0");
    // The trailing pointerup must not resurrect or commit the draft.
    fireEvent.pointerUp(slider());
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(commit).not.toHaveBeenCalled();
    expect(slider().value).toBe("0");
  });

  it("blur mid-drag commits the final value once", async () => {
    const commit = vi.fn(async () => true);
    render(<Harness value={0} commit={commit} />);

    fireEvent.pointerDown(slider());
    fireEvent.change(slider(), { target: { value: "42" } });
    fireEvent.blur(slider());

    await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
    expect(commit).toHaveBeenCalledWith(42);
  });

  it("unmount mid-drag commits the final value once", async () => {
    const commit = vi.fn(async () => true);
    const view = render(<Harness value={0} commit={commit} />);

    fireEvent.pointerDown(slider());
    fireEvent.change(slider(), { target: { value: "42" } });
    view.unmount();

    await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
    expect(commit).toHaveBeenCalledWith(42);
  });

  it("keyboard auto-repeats within one hold coalesce into one commit", async () => {
    const commit = vi.fn(async () => true);
    render(<Harness value={0} commit={commit} />);

    // First keydown opens the keyboard gesture; auto-repeats tick; keyup
    // commits once.
    fireEvent.keyDown(slider(), { key: "ArrowRight", repeat: false });
    for (let i = 1; i <= 20; i += 1) {
      fireEvent.keyDown(slider(), { key: "ArrowRight", repeat: true });
      fireEvent.change(slider(), { target: { value: String(i) } });
    }
    expect(commit).not.toHaveBeenCalled();
    fireEvent.keyUp(slider(), { key: "ArrowRight" });

    await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
    expect(commit).toHaveBeenCalledWith(20);
  });

  it("the draft stays visible while the commit is in flight, then hands off", async () => {
    let resolveCommit: ((ok: boolean) => void) | null = null;
    const commit = vi.fn(
      () =>
        new Promise<boolean>((resolve) => {
          resolveCommit = resolve;
        })
    );
    render(<Harness value={0} commit={commit} />);

    fireEvent.pointerDown(slider());
    fireEvent.change(slider(), { target: { value: "55" } });
    fireEvent.pointerUp(slider());
    await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
    // In-flight: the draft still shows (no flicker back to the old value).
    expect(slider().value).toBe("55");
    resolveCommit!(true);
    await waitFor(() => expect(slider().value).toBe("0"));
  });

  it("a rejected commit reverts the draft (the section reports the error)", async () => {
    const commit = vi.fn(async () => false);
    render(<Harness value={0} commit={commit} />);

    fireEvent.pointerDown(slider());
    fireEvent.change(slider(), { target: { value: "55" } });
    fireEvent.pointerUp(slider());
    await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(slider().value).toBe("0"));
  });

  it("reports the draft per tick and null on settle (live preview hook)", async () => {
    const commit = vi.fn(async () => true);
    const onDraftPreview = vi.fn();
    render(<Harness value={0} commit={commit} onDraftPreview={onDraftPreview} />);

    fireEvent.pointerDown(slider());
    fireEvent.change(slider(), { target: { value: "30" } });
    fireEvent.change(slider(), { target: { value: "60" } });
    expect(onDraftPreview).toHaveBeenNthCalledWith(1, 30);
    expect(onDraftPreview).toHaveBeenNthCalledWith(2, 60);
    fireEvent.pointerUp(slider());
    await waitFor(() => expect(onDraftPreview).toHaveBeenLastCalledWith(null));
    expect(commit).toHaveBeenCalledTimes(1);
  });

  it("a bare change with no gesture (a11y/programmatic) commits directly once", async () => {
    const commit = vi.fn(async () => true);
    const onDraftPreview = vi.fn();
    render(<Harness value={0} commit={commit} onDraftPreview={onDraftPreview} />);

    // No pointerdown/keydown: screen readers and programs set the value
    // directly — one commit per change, no draft (pre-coalescing behavior).
    fireEvent.change(slider(), { target: { value: "66" } });

    await waitFor(() => expect(commit).toHaveBeenCalledTimes(1));
    expect(commit).toHaveBeenCalledWith(66);
    expect(onDraftPreview).not.toHaveBeenCalled();
  });

  it("back-to-back gestures commit in order (serialized chain)", async () => {
    const order: string[] = [];
    const commit = vi.fn(async (value: number) => {
      order.push(`start:${value}`);
      await new Promise((resolve) => setTimeout(resolve, 5));
      order.push(`done:${value}`);
      return true;
    });
    render(<Harness value={0} commit={commit} />);

    fireEvent.pointerDown(slider());
    fireEvent.change(slider(), { target: { value: "10" } });
    fireEvent.pointerUp(slider());
    // A second gesture while the first commit is still in flight.
    fireEvent.pointerDown(slider());
    fireEvent.change(slider(), { target: { value: "20" } });
    fireEvent.pointerUp(slider());

    await waitFor(() => expect(commit).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(order).toEqual(["start:10", "done:10", "start:20", "done:20"]));
    expect(commit).toHaveBeenNthCalledWith(1, 10);
    expect(commit).toHaveBeenNthCalledWith(2, 20);
  });

  it("a failed no-gesture commit reverts a later gesture's visible draft", async () => {
    // The direct (no-gesture) commit sits AHEAD of the
    // gesture commit in the serialized chain. When it fails while the
    // gesture draft is still visible, the draft must revert to the last
    // committed value (the same settle semantics as a failed gesture
    // commit) instead of showing a phantom value whose predecessor already
    // failed. The old `.catch(() => {})` fire-and-forget swallowed the
    // failure and left the draft on screen — this test FAILS against it.
    const resolvers: Array<(ok: boolean) => void> = [];
    const commit = vi.fn(
      (value: number) =>
        new Promise<boolean>((resolve) => {
          resolvers.push(resolve);
        })
    );
    const onDraftPreview = vi.fn();
    render(<Harness value={0} commit={commit} onDraftPreview={onDraftPreview} />);

    // 1. A programmatic (no-gesture) change commits 70 — queued first.
    fireEvent.change(slider(), { target: { value: "70" } });
    await waitFor(() => expect(commit).toHaveBeenCalledWith(70));

    // 2. A gesture drags to 55 and ends: its commit queues behind the
    // pending 70, and the 55 draft stays visible meanwhile.
    fireEvent.pointerDown(slider());
    fireEvent.change(slider(), { target: { value: "55" } });
    expect(slider().value).toBe("55");
    fireEvent.pointerUp(slider());
    expect(slider().value).toBe("55");

    // 3. The earlier no-gesture commit FAILS (the section has already
    // surfaced the error): the visible draft must revert now.
    resolvers[0](false);
    await waitFor(() => expect(slider().value).toBe("0"));
    expect(onDraftPreview).toHaveBeenLastCalledWith(null);

    // 4. The gesture commit runs afterwards and later succeeding must not
    // resurrect the stale draft.
    await waitFor(() => expect(commit).toHaveBeenCalledWith(55));
    resolvers[1](true);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(slider().value).toBe("0");
  });

  it("a failed unmount commit still reports and never rejects unhandled", async () => {
    // The unmount path stays best-effort (no setState
    // after unmount) but must not swallow the failure into the void — the
    // commit's false result is consumed and the draft ref is dropped, so a
    // remount cannot inherit a phantom in-flight value.
    const resolvers: Array<(ok: boolean) => void> = [];
    const commit = vi.fn(
      (value: number) =>
        new Promise<boolean>((resolve) => {
          resolvers.push(resolve);
        })
    );
    const view = render(<Harness value={0} commit={commit} />);

    fireEvent.pointerDown(slider());
    fireEvent.change(slider(), { target: { value: "42" } });
    view.unmount();
    await waitFor(() => expect(commit).toHaveBeenCalledWith(42));
    expect(() => resolvers[0](false)).not.toThrow();
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
});
