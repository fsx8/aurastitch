import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const createMock = vi.fn(async (_opts: Record<string, any>) => ({ destroy: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: vi.fn((path: string) => `asset://${path}`),
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: vi.fn(() => ({
    onDragDropEvent: vi.fn().mockResolvedValue(() => {}),
  })),
}));

vi.mock("./viewer/runtime", () => ({
  loadPanobellaViewerRuntime: vi.fn(async () => ({
    create: createMock,
  })),
}));

import { invoke } from "@tauri-apps/api/core";
import { I18nProvider, useI18n } from "./i18n";
import StandaloneViewerApp from "./StandaloneViewerApp";

function LocaleSetter({ locale }: { locale: any }) {
  const { setLocale } = useI18n();
  React.useEffect(() => {
    setLocale(locale);
  }, [setLocale, locale]);
  return null;
}

function WithLocale({ locale, children }: { locale: any; children: React.ReactNode }) {
  return (
    <I18nProvider>
      <LocaleSetter locale={locale} />
      {children}
    </I18nProvider>
  );
}

const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;

function fileWithPath(name: string, path: string): File {
  const file = new File(["x"], name);
  Object.defineProperty(file, "path", { value: path, writable: false });
  return file;
}

describe("StandaloneViewerApp", () => {
  beforeEach(() => {
    createMock.mockClear();
    invokeMock.mockReset();
    vi.restoreAllMocks();
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "app_get_recent_files") return Promise.resolve([]);
      if (
        cmd === "app_mark_recent_file" ||
        cmd === "app_register_session_target" ||
        cmd === "app_unregister_session_target"
      ) {
        return Promise.resolve(null);
      }
      return Promise.resolve({
        format: "jpeg",
        image_width: 4000,
        image_height: 2000,
        photosphere_equirect: true,
        gps: null,
        heading_deg: null,
        pitch_deg: null,
        roll_deg: null,
      });
    });
  });

  it("opens an initial panorama path in viewer mode", async () => {
    render(
      <WithLocale locale="en">
        <StandaloneViewerApp initialPath="/panos/harbor.jpg" />
      </WithLocale>,
    );

    await waitFor(() => {
      expect(createMock).toHaveBeenCalledTimes(1);
    });

    const opts = createMock.mock.calls[0]?.[0] as any;
    expect(opts.sceneConfig.assets.equirect).toBe("asset:///panos/harbor.jpg");
    expect(await screen.findByLabelText("viewer-active-source")).toHaveTextContent(
      "Panorama scene",
    );
  });

  it("opens a dropped panorama path", async () => {
    render(
      <WithLocale locale="en">
        <StandaloneViewerApp />
      </WithLocale>,
    );
    fireEvent.drop(screen.getByTestId("viewer-drop-zone"), {
      dataTransfer: { files: [fileWithPath("ridge.jpg", "/panos/ridge.jpg")] },
    });

    await waitFor(() => {
      expect(createMock).toHaveBeenCalledTimes(1);
    });

    expect((createMock.mock.calls[0]![0] as any).sceneConfig.scene.title).toBe("ridge.jpg");
  });

  it("shows unsupported input errors clearly", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response(null, { status: 404 }));

    render(
      <WithLocale locale="en">
        <StandaloneViewerApp />
      </WithLocale>,
    );
    fireEvent.drop(screen.getByTestId("viewer-drop-zone"), {
      dataTransfer: { files: [fileWithPath("scene.psd", "/panos/scene.psd")] },
    });

    expect(await screen.findByRole("alert")).toHaveTextContent(
      /not a supported standalone viewer input/i,
    );
    expect(createMock).not.toHaveBeenCalled();
  });

  it("lists recent panorama inputs", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "app_get_recent_files") {
        return Promise.resolve([{ path: "/panos/recent.jpg", kind: "viewer" }]);
      }
      if (
        cmd === "app_mark_recent_file" ||
        cmd === "app_register_session_target" ||
        cmd === "app_unregister_session_target"
      ) {
        return Promise.resolve(null);
      }
      return Promise.resolve({
        format: "jpeg",
        image_width: 4000,
        image_height: 2000,
        photosphere_equirect: true,
        gps: null,
        heading_deg: null,
        pitch_deg: null,
        roll_deg: null,
      });
    });

    render(
      <WithLocale locale="en">
        <StandaloneViewerApp />
      </WithLocale>,
    );

    expect(await screen.findByRole("button", { name: "/panos/recent.jpg" })).toBeInTheDocument();
  });

  it("renders pseudo-locale without breaking key screens", async () => {
    render(
      <WithLocale locale="pseudo">
        <StandaloneViewerApp />
      </WithLocale>,
    );
    const matches = await screen.findAllByText(/\[\[/);
    expect(matches.length).toBeGreaterThan(0);
    expect(screen.getByTestId("viewer-drop-zone")).toBeInTheDocument();
  });
});
