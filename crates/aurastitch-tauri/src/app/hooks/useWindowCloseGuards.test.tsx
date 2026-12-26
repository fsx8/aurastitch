import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { ProjectStateResponse } from "../types";

const m = vi.hoisted(() => ({
  window: { onCloseRequested: vi.fn(), destroy: vi.fn() },
  close: null as null | ((event: { preventDefault: () => void }) => Promise<void>),
  quit: null as null | (() => void),
  listen: vi.fn(),
  invoke: vi.fn(),
  stopClose: vi.fn(),
  stopQuit: vi.fn(),
  mac: false,
}));
vi.mock("../../runtime", () => ({
  appGetCurrentWindow: () => m.window,
  appIsMacLikePlatform: () => m.mac,
  appListen: m.listen,
  appInvoke: m.invoke,
}));
import { useWindowCloseGuards } from "./useWindowCloseGuards";

function mount(confirm = vi.fn(async () => true)) {
  const args = {
    tr: (key: string) => key,
    dialogs: { confirm },
    stateRef: {
      current: { dirty: true, project_path: "/tmp/review.json" } as ProjectStateResponse,
    },
  };
  return { ...renderHook(() => useWindowCloseGuards(args)), confirm };
}

beforeEach(() => {
  vi.clearAllMocks();
  m.mac = false;
  m.close = null;
  m.quit = null;
  m.window.onCloseRequested.mockImplementation(function (this: unknown, handler: typeof m.close) {
    if (this !== m.window) throw new Error("lost Window receiver");
    m.close = handler;
    return Promise.resolve(m.stopClose);
  });
  m.window.destroy.mockResolvedValue(undefined);
  m.invoke.mockResolvedValue(undefined);
  m.listen.mockImplementation((_name, handler) => {
    m.quit = handler;
    return Promise.resolve(m.stopQuit);
  });
});

describe("native close and quit guards", () => {
  it("binds the Window receiver and destroys only after confirmation", async () => {
    const { confirm } = mount();
    const preventDefault = vi.fn();
    await act(async () => {
      await m.close!({ preventDefault });
    });
    expect(preventDefault).toHaveBeenCalledOnce();
    expect(confirm).toHaveBeenCalledOnce();
    expect(m.window.destroy).toHaveBeenCalledOnce();
  });
  it("retains the macOS hide-on-close session without destroying it", async () => {
    m.mac = true;
    const { confirm } = mount();
    const preventDefault = vi.fn();
    await act(async () => {
      await m.close!({ preventDefault });
    });
    expect(preventDefault).toHaveBeenCalledOnce();
    expect(confirm).not.toHaveBeenCalled();
    expect(m.window.destroy).not.toHaveBeenCalled();
  });
  it("cancelled quit stays open; confirmed quit reaches the explicit backend command", async () => {
    const confirm = vi.fn(async () => false);
    mount(confirm);
    await act(async () => {
      m.quit!();
    });
    expect(m.invoke).not.toHaveBeenCalled();
    confirm.mockResolvedValue(true);
    await act(async () => {
      m.quit!();
    });
    await waitFor(() => expect(m.invoke).toHaveBeenCalledWith("app_quit_confirmed"));
  });
  it("releases listeners whose registration finishes after unmount", async () => {
    let finish!: (stop: () => void) => void;
    m.window.onCloseRequested.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const { unmount } = mount();
    unmount();
    await act(async () => {
      finish(m.stopClose);
    });
    expect(m.stopClose).toHaveBeenCalledOnce();
    expect(m.stopQuit).toHaveBeenCalledOnce();
  });
  it("keeps pending confirmation alive when dialog active state changes", async () => {
    let resolve!: (value: boolean) => void;
    const confirm = vi.fn(
      () =>
        new Promise<boolean>((done) => {
          resolve = done;
        }),
    );
    const stateRef = { current: { dirty: true } as ProjectStateResponse };
    const tr = (key: string) => key;
    const { rerender } = renderHook(
      ({ dialogs }) => useWindowCloseGuards({ tr, stateRef, dialogs }),
      {
        initialProps: { dialogs: { confirm, active: false } },
      },
    );
    await act(async () => {
      m.quit!();
    });
    rerender({ dialogs: { confirm, active: true } });
    await act(async () => {
      resolve(true);
    });
    await waitFor(() => expect(m.invoke).toHaveBeenCalledWith("app_quit_confirmed"));
  });
  it("surfaces a rejected native quit command", async () => {
    m.invoke.mockRejectedValueOnce(new Error("quit rejected"));
    const { confirm } = mount();
    await act(async () => {
      m.quit!();
    });
    await waitFor(() =>
      expect(confirm).toHaveBeenLastCalledWith(
        expect.objectContaining({
          title: "Error",
          message: "Error: quit rejected",
        }),
      ),
    );
  });
});
