import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vite-plus/test";

// The preview seam's desktop branch parses the binary
// frames produced by src-tauri (fixed dims header, meta envelope, raw PNG) and
// manages blob-URL lifetimes; without a desktop runtime it must keep answering
// data URLs from the legacy mocked JSON shape.

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args),
  convertFileSrc: (path: string) => path,
}));

import { appPreviewImage, appPreviewImages, revokePreviewUrl, retainPreviewUrl } from "./index";

const PNG_MAGIC = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

function pngBytes(body: number[]): Uint8Array {
  return new Uint8Array([...PNG_MAGIC, ...body]);
}

function u32Le(value: number): number[] {
  return [value & 0xff, (value >>> 8) & 0xff, (value >>> 16) & 0xff, (value >>> 24) & 0xff];
}

function bytesToBuffer(bytes: Uint8Array): ArrayBuffer {
  const out = new ArrayBuffer(bytes.byteLength);
  new Uint8Array(out).set(bytes);
  return out;
}

describe("appPreviewImage seam", () => {
  let createObjectURL: Mock;
  let revokeObjectURL: Mock;
  let blobUrls: string[] = [];

  // jsdom's Blob cannot expose its bytes synchronously; capture the parts the
  // seam hands to the constructor instead.
  class FakeBlob {
    parts: ArrayBuffer[];
    constructor(parts: ArrayBuffer[]) {
      this.parts = parts;
    }
  }
  const originalBlob = globalThis.Blob;

  beforeEach(() => {
    invokeMock.mockReset();
    blobUrls = [];
    createObjectURL = vi.fn(() => {
      const url = `blob:mock-${blobUrls.length + 1}`;
      blobUrls.push(url);
      return url;
    });
    revokeObjectURL = vi.fn();
    (URL as unknown as { createObjectURL: unknown }).createObjectURL = createObjectURL;
    (URL as unknown as { revokeObjectURL: unknown }).revokeObjectURL = revokeObjectURL;
    (globalThis as { Blob?: unknown }).Blob = FakeBlob;
    (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = { metadata: {} };
  });

  afterEach(() => {
    (globalThis as { Blob?: unknown }).Blob = originalBlob;
    delete (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    delete (globalThis as { __AURASTITCH_PROFILE__?: unknown }).__AURASTITCH_PROFILE__;
  });

  it("parses the fixed dims frame of load_image_preview and spreads the dims", async () => {
    const png = pngBytes([1, 2, 3]);
    const frame = new Uint8Array([
      ...u32Le(640),
      ...u32Le(480),
      ...u32Le(320),
      ...u32Le(240),
      ...png,
    ]);
    invokeMock.mockResolvedValue(bytesToBuffer(frame));

    const result = await appPreviewImage("load_image_preview", { path: "/x.png" });

    expect(invokeMock).toHaveBeenCalledWith("load_image_preview", { path: "/x.png" });
    expect(result.url).toMatch(/^blob:mock-/);
    expect(result.original_width).toBe(640);
    expect(result.original_height).toBe(480);
    expect(result.preview_width).toBe(320);
    expect(result.preview_height).toBe(240);

    const blob = createObjectURL.mock.calls[0][0] as FakeBlob;
    const payload = new Uint8Array(blob.parts[0]);
    expect([...payload.slice(0, 8)]).toEqual(PNG_MAGIC);
  });

  it("parses the meta envelope frame and carries the sidecar fields", async () => {
    const png = pngBytes([9]);
    const meta = new TextEncoder().encode(JSON.stringify({ width: 7, warnings: ["w1"] }));
    const frame = new Uint8Array([...u32Le(meta.length), ...meta, ...u32Le(png.length), ...png]);
    invokeMock.mockResolvedValue(bytesToBuffer(frame));

    const result = await appPreviewImage<{ width: number; warnings: string[] }>(
      "editor_render_preview",
      { max_dimension: 2048 },
    );

    expect(result.url).toMatch(/^blob:mock-/);
    expect(result.width).toBe(7);
    expect(result.warnings).toEqual(["w1"]);
  });

  it("treats a raw PNG payload as a pure-image response with no sidecar", async () => {
    invokeMock.mockResolvedValue(bytesToBuffer(pngBytes([4, 5])));

    const result = await appPreviewImage("vignetting_get_preview", { lens_group_id: "g" });

    expect(result.url).toMatch(/^blob:mock-/);
    expect(Object.keys(result)).toEqual(["url"]);
  });

  it("splits the multi-image envelope for the patch mask preview", async () => {
    const base = pngBytes([1]);
    const overlay = pngBytes([2]);
    const meta = new TextEncoder().encode(JSON.stringify({ width: 3, height: 4 }));
    const frame = new Uint8Array([
      ...u32Le(meta.length),
      ...meta,
      ...u32Le(base.length),
      ...base,
      ...u32Le(overlay.length),
      ...overlay,
    ]);
    invokeMock.mockResolvedValue(bytesToBuffer(frame));

    const result = await appPreviewImages("project_patch_get_mask_preview", { patch_id: "p" });

    expect(result.urls).toHaveLength(2);
    expect(result.width).toBe(3);
    expect(result.height).toBe(4);
  });

  it("falls back to data URLs from the mocked JSON shape without a desktop runtime", async () => {
    delete (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    invokeMock.mockResolvedValue({
      png_base64: "aGVsbG8=",
      width: 2048,
      height: 1024,
      warnings: [],
    });

    const result = await appPreviewImage<{ width: number }>("editor_render_preview");

    expect(result.url).toBe("data:image/png;base64,aGVsbG8=");
    expect(result.width).toBe(2048);
    expect("png_base64" in result).toBe(false);
    expect(createObjectURL).not.toHaveBeenCalled();
  });

  it("treats the browser-mock harness as the mock path even though it fakes a desktop runtime", async () => {
    // The profile harness (mockWindows) installs __TAURI_INTERNALS__.metadata,
    // but marks the window with __AURASTITCH_PROFILE__; its IPC still answers
    // the legacy JSON shapes.
    (globalThis as { __AURASTITCH_PROFILE__?: unknown }).__AURASTITCH_PROFILE__ = {
      scenario: "large-project",
    };
    invokeMock.mockResolvedValue({ png_base64: "aGVsbG8=", width: 1, height: 1 });

    const result = await appPreviewImage<{ width: number }>("editor_render_preview");

    expect(result.url).toBe("data:image/png;base64,aGVsbG8=");
    expect(createObjectURL).not.toHaveBeenCalled();
  });

  it("revokes blob URLs when the last reference is dropped and retains aliased URLs", async () => {
    invokeMock.mockResolvedValue(bytesToBuffer(pngBytes([])));

    const first = await appPreviewImage("vignetting_get_preview");
    revokePreviewUrl(first.url);
    expect(revokeObjectURL).toHaveBeenCalledWith(first.url);

    // Aliased (retained) URLs survive a revoke until every holder released them.
    const second = await appPreviewImage("vignetting_get_preview");
    retainPreviewUrl(second.url);
    revokePreviewUrl(second.url);
    expect(revokeObjectURL).not.toHaveBeenCalledWith(second.url);
    revokePreviewUrl(second.url);
    expect(revokeObjectURL).toHaveBeenCalledWith(second.url);

    // Data URLs are never revoked (mock path stays untouched).
    revokePreviewUrl("data:image/png;base64,aGVsbG8=");
    expect(revokeObjectURL).toHaveBeenCalledTimes(2);
  });
});
