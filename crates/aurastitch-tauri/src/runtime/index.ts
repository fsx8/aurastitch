import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type Event as TauriEvent } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

export type AppEvent<T> = TauriEvent<T>;
export type AppWindow = ReturnType<typeof getCurrentWindow>;
export type AppWindowDragDropEvent = {
  payload: {
    type: "enter" | "over" | "drop" | "leave";
    paths: string[];
  };
};

export function hasDesktopRuntime() {
  return !!(globalThis as { __TAURI_INTERNALS__?: { metadata?: unknown } }).__TAURI_INTERNALS__
    ?.metadata;
}

export function appInvoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return args === undefined ? invoke<T>(command) : invoke<T>(command, args);
}

export function appListen<T>(
  event: string,
  handler: (event: AppEvent<T>) => void,
): Promise<() => void> {
  return listen<T>(event, handler);
}

export function appGetCurrentWindow(): AppWindow {
  return getCurrentWindow();
}

/** Set the theme of the native window: title bar, menus, and what the page gets
 * as the system scheme. `null` follows the system. No-op without the Tauri
 * window API. */
export function appSetWindowTheme(theme: "light" | "dark" | null): void {
  if (!hasDesktopRuntime()) return;
  const current = appGetCurrentWindow() as { setTheme?: (theme: string | null) => Promise<void> };
  current.setTheme?.(theme).catch(() => {});
}

/**
 * Set the OS window title (dirty `*` marker). No-op where the Tauri
 * window API is unavailable (browser harness, tests).
 *
 * The native title was observed stuck on "Untitled project"
 * while the document title showed the opened project — the one-shot
 * `setTitle` promise was rejected (e.g. the IPC bridge still initializing at
 * boot) and the failure was swallowed. Retry a couple of times with a
 * backoff instead.
 *
 * After a crash-restart boot, the whole retry backoff can
 * still land before the IPC bridge comes up, leaving the OS title stale
 * until the next project-state change or a window focus. Every call
 * therefore also schedules a late verify-and-reassert: read the native title
 * back and re-apply the latest desired title when it does not match
 * (unconditionally when the read-back API is unavailable), re-arming a
 * bounded number of times while the read-back itself keeps failing. A
 * module-level generation counter keeps any in-flight late attempt from
 * clobbering a newer title.
 */
const WINDOW_TITLE_RETRY_BASE_MS = 250;
const WINDOW_TITLE_VERIFY_DELAY_MS = 12_000;
const WINDOW_TITLE_VERIFY_MAX_REARMS = 3;

let latestWindowTitle: string | null = null;
let windowTitleGeneration = 0;
let windowTitleVerifyTimer: number | null = null;
let windowTitleVerifyRearms = 0;

function verifyWindowTitle(gen: number): void {
  windowTitleVerifyTimer = null;
  if (gen !== windowTitleGeneration) return;
  const title = latestWindowTitle;
  if (title === null) return;
  const current = appGetCurrentWindow() as {
    title?: () => Promise<string>;
    setTitle?: (title: string) => Promise<void>;
  };
  if (typeof current.setTitle !== "function") return;
  const setTitle = current.setTitle.bind(current);
  const reassert = (): void => {
    if (gen !== windowTitleGeneration) return;
    setTitle(title).catch(() => {});
  };
  if (typeof current.title !== "function") {
    reassert();
    return;
  }
  current.title
    .bind(current)()
    .then(
      (native) => {
        if (native !== title) reassert();
      },
      () => {
        // The bridge is still not answering: re-arm the check a bounded number
        // of times before giving up until the next title change.
        if (
          gen === windowTitleGeneration &&
          windowTitleVerifyRearms < WINDOW_TITLE_VERIFY_MAX_REARMS
        ) {
          windowTitleVerifyRearms += 1;
          windowTitleVerifyTimer = window.setTimeout(
            () => verifyWindowTitle(gen),
            WINDOW_TITLE_VERIFY_DELAY_MS,
          );
        }
      },
    );
}

export function appSetWindowTitle(title: string): void {
  latestWindowTitle = title;
  const current = appGetCurrentWindow() as { setTitle?: (title: string) => Promise<void> };
  if (typeof current.setTitle !== "function") return;
  const setTitle = current.setTitle.bind(current);
  const gen = ++windowTitleGeneration;
  const attempt = (retries: number, delayMs: number): void => {
    setTitle(title).catch(() => {
      if (gen !== windowTitleGeneration || retries <= 0) return;
      window.setTimeout(() => attempt(retries - 1, delayMs * 4), delayMs);
    });
  };
  attempt(2, WINDOW_TITLE_RETRY_BASE_MS);
  if (windowTitleVerifyTimer !== null) window.clearTimeout(windowTitleVerifyTimer);
  windowTitleVerifyRearms = 0;
  windowTitleVerifyTimer = window.setTimeout(
    () => verifyWindowTitle(gen),
    WINDOW_TITLE_VERIFY_DELAY_MS,
  );
}

export function appOnCurrentWindowDragDrop(
  handler: (event: AppWindowDragDropEvent) => void,
): Promise<() => void> {
  const currentWindow = appGetCurrentWindow() as {
    onDragDropEvent?: (handler: (event: AppWindowDragDropEvent) => void) => Promise<() => void>;
  };
  if (typeof currentWindow.onDragDropEvent !== "function") {
    return Promise.reject(new Error("Drag/drop window events are unavailable"));
  }
  return currentWindow.onDragDropEvent(handler);
}

export function appConvertFileSrc(path: string): string {
  return convertFileSrc(path);
}

export function appIsMacLikePlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  const platform = navigator.platform || "";
  const userAgent = navigator.userAgent || "";
  return /Mac|iPhone|iPad|iPod/i.test(platform) || /Mac OS X/i.test(userAgent);
}

// ---- Preview image seam ----
//
// Preview commands no longer inline their PNG payload as a base64 JSON string.
// On the desktop runtime the backend returns raw binary frames, which `invoke`
// resolves to an ArrayBuffer; this bridge turns them into blob URLs. In the
// browser-mock harness, jsdom, and plain browsers the mocked commands still
// answer the legacy JSON shape and the bridge builds data URLs exactly as
// consumers did before — mock/jsdom behavior is unchanged by design. Note the
// branch cannot use `hasDesktopRuntime()` alone: the browser-mock harness
// fakes the Tauri internals on purpose (see `hasRawPreviewRuntime`).

/** Sidecar metadata that rides along a preview frame (never the heavy payload). */
export type PreviewFrameMeta = Record<string, unknown>;

/** Single-image preview result: `url` plus the command's sidecar fields. */
export type PreviewImage<M extends PreviewFrameMeta = PreviewFrameMeta> = {
  url: string;
} & M;

/** Multi-image preview result (e.g. patch mask preview: base + overlay). */
export type PreviewImageSet<M extends PreviewFrameMeta = PreviewFrameMeta> = {
  urls: string[];
} & M;

/**
 * Commands whose desktop frame is the fixed image-preview header
 * `[u32 LE original_w][u32 LE original_h][u32 LE preview_w][u32 LE preview_h][PNG]`
 * (see `encode_image_preview_frame_bytes` in src-tauri/src/main.rs). All other
 * raw desktop frames start either with the PNG magic (pure-image commands) or
 * with the `[u32 LE meta_len][meta JSON]([u32 LE png_len][PNG])...` envelope.
 */
const FIXED_DIMS_PREVIEW_COMMANDS: ReadonlySet<string> = new Set([
  "load_image_preview",
  "load_image_preview_by_id",
  "image_render_warped_thumb",
]);

const PNG_MAGIC: readonly number[] = [0x89, 0x50, 0x4e, 0x47];

/** Fields the browser-mock responses still use for the heavy payloads. */
const MOCK_PNG_FIELDS: readonly string[] = ["base_png_base64", "png_base64", "overlay_png_base64"];

/**
 * Reference counts for live blob URLs. `appPreviewImage` seeds each created
 * URL with one reference owned by the fetching consumer; holders that alias a
 * URL (e.g. the editor before/after baseline snapshot) retain it so a preview
 * replacement cannot revoke the URL out from under them.
 */
const previewUrlRefs = new Map<string, number>();

function createPngBlobUrl(bytes: Uint8Array): string {
  // Copy into a fresh ArrayBuffer: `bytes` may be a view into a larger
  // response buffer, and Blob needs the exact slice.
  const copy = new ArrayBuffer(bytes.byteLength);
  new Uint8Array(copy).set(bytes);
  const url = URL.createObjectURL(new Blob([copy], { type: "image/png" }));
  previewUrlRefs.set(url, 1);
  return url;
}

/** Take one additional reference on a preview URL (no-op for data URLs). */
export function retainPreviewUrl(url: string): void {
  if (!url.startsWith("blob:")) return;
  previewUrlRefs.set(url, (previewUrlRefs.get(url) ?? 1) + 1);
}

/**
 * Drop one reference on a preview URL, revoking it when the last reference is
 * gone (no-op for data URLs, unknown URLs, or missing ObjectURL support).
 */
export function revokePreviewUrl(url: string | null | undefined): void {
  if (!url || !url.startsWith("blob:")) return;
  const refs = previewUrlRefs.get(url) ?? 1;
  if (refs > 1) {
    previewUrlRefs.set(url, refs - 1);
    return;
  }
  previewUrlRefs.delete(url);
  try {
    URL.revokeObjectURL(url);
  } catch {
    // jsdom and exotic environments may lack revokeObjectURL; nothing to do.
  }
}

function startsWithPngMagic(bytes: Uint8Array): boolean {
  return (
    bytes.length >= PNG_MAGIC.length && PNG_MAGIC.every((byte, index) => bytes[index] === byte)
  );
}

function parsePreviewFrame(
  command: string,
  buffer: ArrayBuffer,
): {
  meta: PreviewFrameMeta;
  images: Uint8Array[];
} {
  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);

  if (FIXED_DIMS_PREVIEW_COMMANDS.has(command)) {
    if (bytes.length < 20) {
      throw new Error(`truncated image preview frame from ${command}`);
    }
    const readU32 = (offset: number) => view.getUint32(offset, true);
    return {
      meta: {
        original_width: readU32(0),
        original_height: readU32(4),
        preview_width: readU32(8),
        preview_height: readU32(12),
      },
      images: [bytes.subarray(16)],
    };
  }

  // Pure-image commands return the raw PNG stream with no sidecar.
  if (startsWithPngMagic(bytes)) {
    return { meta: {}, images: [bytes] };
  }

  // Envelope: [u32 LE meta_len][meta JSON]([u32 LE png_len][PNG])...
  if (bytes.length < 4) {
    throw new Error(`truncated preview frame from ${command}`);
  }
  const metaLen = view.getUint32(0, true);
  let offset = 4;
  if (offset + metaLen > bytes.length) {
    throw new Error(`truncated preview frame meta from ${command}`);
  }
  const meta = JSON.parse(
    new TextDecoder().decode(bytes.subarray(offset, offset + metaLen)),
  ) as PreviewFrameMeta;
  offset += metaLen;
  const images: Uint8Array[] = [];
  while (offset + 4 <= bytes.length) {
    const pngLen = view.getUint32(offset, true);
    offset += 4;
    if (offset + pngLen > bytes.length) {
      throw new Error(`truncated preview frame image from ${command}`);
    }
    images.push(bytes.subarray(offset, offset + pngLen));
    offset += pngLen;
  }
  if (images.length === 0) {
    throw new Error(`preview frame from ${command} carries no image payload`);
  }
  return { meta, images };
}

function mockPreviewDataUrls(raw: unknown): { urls: string[]; meta: PreviewFrameMeta } {
  if (raw === null || typeof raw !== "object") {
    throw new Error("preview command returned no mock payload");
  }
  const meta: PreviewFrameMeta = { ...(raw as PreviewFrameMeta) };
  const urls: string[] = [];
  for (const field of MOCK_PNG_FIELDS) {
    const value = meta[field];
    if (typeof value === "string") {
      urls.push(`data:image/png;base64,${value}`);
      delete meta[field];
    }
  }
  const list = meta.pngs_base64;
  if (Array.isArray(list)) {
    urls.push(...list.map((png) => `data:image/png;base64,${String(png)}`));
    delete meta.pngs_base64;
    return { urls, meta };
  }
  if (urls.length === 0) {
    throw new Error("mock preview response carries no PNG payload");
  }
  return { urls, meta };
}

async function appPreviewFrame(
  command: string,
  args: Record<string, unknown> | undefined,
): Promise<{ urls: string[]; meta: PreviewFrameMeta }> {
  if (hasRawPreviewRuntime()) {
    const buffer = await appInvoke<ArrayBuffer>(command, args);
    const parsed = parsePreviewFrame(command, buffer);
    return { urls: parsed.images.map((bytes) => createPngBlobUrl(bytes)), meta: parsed.meta };
  }
  const raw = await appInvoke<unknown>(command, args);
  return mockPreviewDataUrls(raw);
}

/**
 * Whether preview commands answer raw binary frames. `hasDesktopRuntime()`
 * alone cannot tell: the browser-mock harness deliberately fakes the Tauri
 * internals (`mockWindows` installs `__TAURI_INTERNALS__.metadata` so the real
 * `@tauri-apps/api` layer works), but its IPC keeps answering the legacy JSON
 * shapes. The profile harness marks the window with `__AURASTITCH_PROFILE__`,
 * which is the authoritative "this is the mocked runtime" signal.
 */
function hasRawPreviewRuntime(): boolean {
  return (
    hasDesktopRuntime() &&
    !(globalThis as { __AURASTITCH_PROFILE__?: unknown }).__AURASTITCH_PROFILE__
  );
}

/**
 * Fetch one preview image through the IPC seam.
 *
 * Desktop: raw binary frame → blob URL (`revokePreviewUrl` when done).
 * Mock/jsdom: legacy `{ png_base64, ... }` JSON → data URL (unchanged behavior).
 * The resolved object carries `url` plus the command's sidecar metadata fields.
 */
export async function appPreviewImage<M extends PreviewFrameMeta = PreviewFrameMeta>(
  command: string,
  args?: Record<string, unknown>,
): Promise<PreviewImage<M>> {
  const frame = await appPreviewFrame(command, args);
  return { url: frame.urls[0], ...frame.meta } as PreviewImage<M>;
}

/**
 * Fetch a multi-image preview frame (e.g. `project_patch_get_mask_preview`
 * answers base then overlay). Sidecar metadata is spread alongside `urls`.
 */
export async function appPreviewImages<M extends PreviewFrameMeta = PreviewFrameMeta>(
  command: string,
  args?: Record<string, unknown>,
): Promise<PreviewImageSet<M>> {
  const frame = await appPreviewFrame(command, args);
  return { urls: frame.urls, ...frame.meta } as PreviewImageSet<M>;
}
