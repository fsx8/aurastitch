import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

/**
 * After a crash-restart boot the whole early
 * retry backoff of `setTitle` can land before the IPC bridge comes up, which
 * used to leave the native title stale until the next project-state change
 * or window focus. The late verify-and-reassert must fix the title on its
 * own, and a superseded call must never clobber a newer title.
 */

const mocks = vi.hoisted(() => ({
  windowApi: undefined as
    | {
        setTitle?: ReturnType<typeof vi.fn>;
        title?: ReturnType<typeof vi.fn>;
      }
    | undefined,
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => mocks.windowApi,
}));

import { appSetWindowTitle } from "./index";

const VERIFY_DELAY_MS = 12_000;

describe("appSetWindowTitle late verify-and-reassert", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mocks.windowApi = { setTitle: vi.fn().mockResolvedValue(undefined) };
  });

  afterEach(() => {
    vi.useRealTimers();
    mocks.windowApi = undefined;
  });

  it("re-asserts the latest title when the native title read-back is stale", async () => {
    const setTitle = mocks.windowApi!.setTitle!;
    // Boot window: every early attempt (initial + full backoff) is rejected
    // because the IPC bridge is not up yet.
    setTitle.mockRejectedValue(new Error("bridge down"));
    appSetWindowTitle("project.json — AuraStitch");
    expect(setTitle).toHaveBeenCalledTimes(1);
    expect(setTitle).toHaveBeenLastCalledWith("project.json — AuraStitch");

    // Simulate the bridge coming up after the backoff gave up, with the
    // native title still at its boot default.
    setTitle.mockResolvedValue(undefined);
    mocks.windowApi!.title = vi.fn().mockResolvedValue("Untitled project — AuraStitch");
    await vi.advanceTimersByTimeAsync(VERIFY_DELAY_MS);

    expect(mocks.windowApi!.title).toHaveBeenCalledTimes(1);
    expect(setTitle).toHaveBeenLastCalledWith("project.json — AuraStitch");
    expect(setTitle.mock.calls.length).toBeGreaterThan(1);
  });

  it("skips the re-assert when the read-back already matches", async () => {
    const setTitle = mocks.windowApi!.setTitle!;
    setTitle.mockResolvedValue(undefined);
    mocks.windowApi!.title = vi.fn().mockResolvedValue("B — AuraStitch");
    appSetWindowTitle("B — AuraStitch");
    await vi.advanceTimersByTimeAsync(VERIFY_DELAY_MS);
    expect(setTitle).toHaveBeenCalledTimes(1);
  });

  it("never re-applies a superseded title", async () => {
    const setTitle = mocks.windowApi!.setTitle!;
    setTitle.mockRejectedValue(new Error("bridge down"));
    appSetWindowTitle("A — AuraStitch");
    // The user (or a project-state change) sets a newer title before any
    // late check fires.
    setTitle.mockResolvedValue(undefined);
    mocks.windowApi!.title = vi.fn().mockResolvedValue("boot default");
    appSetWindowTitle("B — AuraStitch");

    await vi.advanceTimersByTimeAsync(VERIFY_DELAY_MS * 5);

    // "A" was attempted exactly once (its immediate call); every late write
    // carries the newest title only.
    const lateCalls = setTitle.mock.calls.slice(1);
    for (const [called] of lateCalls) {
      expect(called).toBe("B — AuraStitch");
    }
    expect(setTitle).toHaveBeenLastCalledWith("B — AuraStitch");
  });

  it("re-arms a bounded number of times while the read-back keeps failing", async () => {
    const setTitle = mocks.windowApi!.setTitle!;
    setTitle.mockResolvedValue(undefined);
    const readBack = vi.fn().mockRejectedValue(new Error("bridge down"));
    mocks.windowApi!.title = readBack;

    appSetWindowTitle("T — AuraStitch");
    // Initial verify + WINDOW_TITLE_VERIFY_MAX_REARMS (3) re-arms, then the
    // check gives up until the next title change.
    await vi.advanceTimersByTimeAsync(VERIFY_DELAY_MS * 10);
    expect(readBack).toHaveBeenCalledTimes(4);
  });

  it("leaves the module state untouched when no window API exists", () => {
    mocks.windowApi = { setTitle: undefined };
    expect(() => appSetWindowTitle("X")).not.toThrow();
  });
});
