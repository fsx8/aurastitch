import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: vi.fn((path: string) => `asset://${path}`),
  invoke: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";
import {
  isRawPanoramaPath,
  joinFsPath,
  pathBasename,
  pathDirname,
  resolveViewerOpenRequest,
} from "./support";

const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;

describe("standalone viewer support", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    vi.restoreAllMocks();
  });

  it("handles raw panorama paths and requests embedded metadata summary", async () => {
    invokeMock.mockResolvedValue({
      format: "jpeg",
      image_width: 6000,
      image_height: 3000,
      photosphere_equirect: true,
      gps: null,
      heading_deg: 90,
      pitch_deg: 4,
      roll_deg: -2,
    });

    const request = await resolveViewerOpenRequest("/panos/city.jpg");

    expect(request.kind).toBe("scene");
    if (request.kind !== "scene") {
      throw new Error("expected scene request");
    }
    expect(request.title).toBe("city.jpg");
    expect(request.sceneConfigUrl).toBe("asset:///panos/city.jpg");
    expect(request.sceneConfig.assets).toEqual({ equirect: "asset:///panos/city.jpg" });
    expect(request.sceneConfig.metadata).toEqual({ heading_deg: 90, pitch_deg: 4, roll_deg: -2 });
    expect(invokeMock).toHaveBeenCalledWith("image_embedded_metadata_summary", {
      path: "/panos/city.jpg",
    });
  });

  it("prefers tour bundles when opening a bundle directory", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === "asset:///bundle/tour.json") {
        return new Response(
          JSON.stringify({
            version: 1,
            initial_scene: "lobby",
            scenes: [{ id: "lobby", config: "config.json" }],
          }),
        );
      }
      return new Response(null, { status: 404 });
    });

    const request = await resolveViewerOpenRequest("/bundle");

    expect(request.kind).toBe("tour");
    if (request.kind !== "tour") {
      throw new Error("expected tour request");
    }
    expect(request.tourConfigUrl).toBe("asset:///bundle/tour.json");
    expect(request.subtitle_key).toContain("tour");
  });

  it("builds a deep-zoom scene request from manifest.json", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(
        JSON.stringify({
          version: 1,
          layout: "aurastitch-deepzoom-v1",
          width: 12000,
          height: 6000,
        }),
      ),
    );

    const request = await resolveViewerOpenRequest("/bundle/assets/deepzoom/manifest.json");

    expect(request.kind).toBe("scene");
    if (request.kind !== "scene") {
      throw new Error("expected scene request");
    }
    expect(request.sceneConfig.deep_zoom_manifest).toBe(
      "asset:///bundle/assets/deepzoom/manifest.json",
    );
    expect(request.sceneConfig.mode).toBe("equirect");
  });

  it("accepts schema-compatible viewer json filenames", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(
        JSON.stringify({
          version: 2,
          mode: "equirect",
          width: 8000,
          height: 4000,
          assets: { equirect: "panorama.jpg" },
          metadata: { heading_deg: 22 },
          scene: { id: "scene", title: "Harbor" },
        }),
      ),
    );

    const request = await resolveViewerOpenRequest("/bundle/harbor.viewer.json");

    expect(request.kind).toBe("scene");
    if (request.kind !== "scene") {
      throw new Error("expected scene request");
    }
    expect(request.sceneConfigUrl).toBe("asset:///bundle/harbor.viewer.json");
  });

  it("returns a clear error for unsupported inputs", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response(null, { status: 404 }));

    await expect(resolveViewerOpenRequest("/bundle/pano.psd")).rejects.toThrow(
      /not a supported standalone viewer input/i,
    );
  });

  it("normalizes basic path helpers", () => {
    expect(pathBasename("C:\\panos\\city.jpg")).toBe("city.jpg");
    expect(pathDirname("C:\\panos\\city.jpg")).toBe("C:\\panos");
    expect(joinFsPath("C:\\panos", "deepzoom/manifest.json")).toBe(
      "C:\\panos\\deepzoom\\manifest.json",
    );
    expect(isRawPanoramaPath("/panos/city.tiff")).toBe(true);
    expect(isRawPanoramaPath("/panos/city.exr")).toBe(false);
  });
});
