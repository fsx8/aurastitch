/**
 * Source-texture residency: sources upload once via
 * the binary IPC seam (`load_image_preview_by_id`, bounded long edge) as
 * sRGB-decoded GPU textures, with a byte-budget LRU. The actual limit at
 * 50–200 images is VRAM residency, not texture units (the renderer is
 * multi-pass — one source texture bound per pass).
 */

import { appPreviewImage, revokePreviewUrl } from "../../runtime";
import type { WebGL2 } from "./gl/backend";

export type TextureRequest = {
  imageId: number;
  /** Bounded long edge for the proxy upload (interaction default). */
  maxDimension: number;
};

type ResidentTexture = {
  glTexture: WebGLTexture;
  width: number;
  height: number;
  bytes: number;
  lastUse: number;
};

const DEFAULT_BUDGET_BYTES = 1024 * 1024 * 1024; // ~1 GiB proxy budget (§8)

export class TextureCache {
  private resident = new Map<number, ResidentTexture>();
  private pending = new Map<number, Promise<WebGLTexture | null>>();
  private clock = 0;
  private bytes = 0;

  constructor(
    private gl: WebGL2,
    private budgetBytes: number = DEFAULT_BUDGET_BYTES,
    /** Fetches the PNG bytes for an image (binary seam; injectable for tests). */
    private fetchPreview: (
      imageId: number,
      maxDimension: number,
    ) => Promise<{
      url: string;
      revoke: () => void;
      /** Original source dimensions when the seam carries them. */
      originalWidth?: number;
      originalHeight?: number;
    }> = async (imageId, maxDimension) => {
      const result = await appPreviewImage<{
        width?: number;
        height?: number;
        original_width?: number;
        original_height?: number;
      }>("load_image_preview_by_id", { image_id: imageId, max_dimension: maxDimension });
      return {
        url: result.url,
        revoke: () => revokePreviewUrl(result.url),
        originalWidth: result.original_width,
        originalHeight: result.original_height,
      };
    },
    /** Notified with the source dimensions when first known. */
    private onImageSize?: (imageId: number, width: number, height: number) => void,
  ) {}

  /** Resident byte total (diagnostics). */
  get bytesResident(): number {
    return this.bytes;
  }

  has(imageId: number): boolean {
    return this.resident.has(imageId);
  }

  /** Mark use (LRU clock) and return the texture handle, or null while loading. */
  get(imageId: number): WebGLTexture | null {
    const entry = this.resident.get(imageId);
    if (!entry) return null;
    entry.lastUse = ++this.clock;
    return entry.glTexture;
  }

  /**
   * Ensure the texture is resident; resolves once uploaded. Concurrent
   * requests for the same image coalesce.
   */
  async ensure(request: TextureRequest): Promise<WebGLTexture | null> {
    const existing = this.resident.get(request.imageId);
    if (existing) {
      existing.lastUse = ++this.clock;
      return existing.glTexture;
    }
    const inflight = this.pending.get(request.imageId);
    if (inflight) return inflight;
    const load = this.loadAndUpload(request);
    this.pending.set(request.imageId, load);
    try {
      return await load;
    } finally {
      this.pending.delete(request.imageId);
    }
  }

  private async loadAndUpload(request: TextureRequest): Promise<WebGLTexture | null> {
    try {
      const { url, revoke, originalWidth, originalHeight } = await this.fetchPreview(
        request.imageId,
        request.maxDimension,
      );
      try {
        if (originalWidth && originalHeight) {
          this.onImageSize?.(request.imageId, originalWidth, originalHeight);
        }
        if (!this.residentAvailable()) return null;
        const image = await this.decode(url);
        if (!image) return null;
        const gl = this.gl;
        const texture = gl.createTexture();
        if (!texture) return null;
        gl.bindTexture(gl.TEXTURE_2D, texture);
        gl.texImage2D(
          gl.TEXTURE_2D,
          0,
          gl.SRGB8_ALPHA8,
          gl.RGBA,
          gl.UNSIGNED_BYTE,
          image as TexImageSource,
        );
        gl.generateMipmap(gl.TEXTURE_2D);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
        const width = (image as HTMLImageElement).naturalWidth || image.width;
        const height = (image as HTMLImageElement).naturalHeight || image.height;
        const entry: ResidentTexture = {
          glTexture: texture,
          width,
          height,
          bytes: width * height * 4 * 1.33, // + mip chain
          lastUse: ++this.clock,
        };
        this.resident.set(request.imageId, entry);
        this.bytes += entry.bytes;
        this.evictOverBudget(request.imageId);
        return texture;
      } finally {
        revoke();
      }
    } catch {
      // Missing/unreadable source: the image draws as a footprint outline
      // only (overlays keep working); the renderer never fails hard here.
      return null;
    }
  }

  private decode(url: string): Promise<{
    width: number;
    height: number;
    naturalWidth?: number;
    naturalHeight?: number;
  } | null> {
    return new Promise((resolve) => {
      const image = new Image();
      image.onload = () => resolve(image);
      image.onerror = () => resolve(null);
      image.src = url;
    });
  }

  private residentAvailable(): boolean {
    return !this.gl.isContextLost();
  }

  private evictOverBudget(protectedId: number): void {
    while (this.bytes > this.budgetBytes) {
      let oldestId: number | null = null;
      let oldest = Number.POSITIVE_INFINITY;
      for (const [id, entry] of this.resident) {
        if (id === protectedId) continue;
        if (entry.lastUse < oldest) {
          oldest = entry.lastUse;
          oldestId = id;
        }
      }
      if (oldestId === null) break;
      this.evict(oldestId);
    }
  }

  private evict(imageId: number): void {
    const entry = this.resident.get(imageId);
    if (!entry) return;
    this.gl.deleteTexture(entry.glTexture);
    this.resident.delete(imageId);
    this.bytes -= entry.bytes;
  }

  dispose(): void {
    for (const id of [...this.resident.keys()]) this.evict(id);
  }
}
