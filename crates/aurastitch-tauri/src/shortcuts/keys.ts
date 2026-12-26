import { appIsMacLikePlatform } from "../runtime";

export type KeyCombo = string;

type ComposingKeyboardEvent = KeyboardEvent & { isComposing?: boolean };

const MOD_TOKENS = new Set(["mod"]);
const CTRL_TOKENS = new Set(["ctrl", "control"]);
const META_TOKENS = new Set(["meta", "cmd", "command"]);
const ALT_TOKENS = new Set(["alt", "option", "opt"]);
const SHIFT_TOKENS = new Set(["shift"]);

function normalizeKeyToken(raw: string): string {
  const s = raw.trim();
  if (!s) return "";

  const lower = s.toLowerCase();
  if (lower === "esc") return "Escape";
  if (lower === "space" || lower === " ") return "Space";
  if (lower === "del") return "Delete";
  if (lower === "left") return "ArrowLeft";
  if (lower === "right") return "ArrowRight";
  if (lower === "up") return "ArrowUp";
  if (lower === "down") return "ArrowDown";

  // Letters and digits.
  if (s.length === 1) {
    const c = s.toUpperCase();
    return c;
  }

  // Preserve known DOM key names (e.g., Enter, Escape, Backspace).
  return s[0].toUpperCase() + s.slice(1);
}

export function isMacLikePlatform(): boolean {
  return appIsMacLikePlatform();
}

export function normalizeKeyCombo(input: string): KeyCombo | null {
  const parts = input
    .split("+")
    .map((p) => p.trim())
    .filter((p) => p.length > 0);
  if (parts.length === 0) return null;

  let key: string | null = null;
  let mod = false;
  let ctrl = false;
  let meta = false;
  let alt = false;
  let shift = false;

  for (const raw of parts) {
    const lower = raw.toLowerCase();
    if (MOD_TOKENS.has(lower)) {
      mod = true;
      continue;
    }
    if (CTRL_TOKENS.has(lower)) {
      ctrl = true;
      continue;
    }
    if (META_TOKENS.has(lower)) {
      meta = true;
      continue;
    }
    if (ALT_TOKENS.has(lower)) {
      alt = true;
      continue;
    }
    if (SHIFT_TOKENS.has(lower)) {
      shift = true;
      continue;
    }

    if (key !== null) return null;
    key = normalizeKeyToken(raw);
  }

  if (!key) return null;

  const out: string[] = [];
  if (mod) out.push("Mod");
  if (ctrl) out.push("Ctrl");
  if (meta) out.push("Meta");
  if (alt) out.push("Alt");
  if (shift) out.push("Shift");
  out.push(key);
  return out.join("+");
}

export function eventToKeyCombo(e: KeyboardEvent): KeyCombo | null {
  if ((e as ComposingKeyboardEvent).isComposing) return null;
  const keyRaw = e.key;
  if (!keyRaw) return null;
  if (
    keyRaw === "Shift" ||
    keyRaw === "Control" ||
    keyRaw === "Meta" ||
    keyRaw === "Alt" ||
    keyRaw === "Dead" ||
    keyRaw === "Unidentified"
  ) {
    return null;
  }

  const isMac = isMacLikePlatform();
  const modPressed = isMac ? e.metaKey : e.ctrlKey;

  const key = normalizeKeyToken(keyRaw === " " ? "Space" : keyRaw);

  const tokens: string[] = [];
  if (modPressed) tokens.push("Mod");

  // Allow explicit Ctrl/Meta combos too (mostly for mac where Ctrl is distinct).
  if (e.ctrlKey && !(modPressed && !isMac)) tokens.push("Ctrl");
  if (e.metaKey && !(modPressed && isMac)) tokens.push("Meta");
  if (e.altKey) tokens.push("Alt");
  if (e.shiftKey) tokens.push("Shift");

  // Canonicalize modifier ordering.
  const order = new Map<string, number>([
    ["Mod", 1],
    ["Ctrl", 2],
    ["Meta", 3],
    ["Alt", 4],
    ["Shift", 5],
  ]);
  tokens.sort((a, b) => (order.get(a) ?? 99) - (order.get(b) ?? 99));
  tokens.push(key);

  return tokens.join("+");
}

export function formatKeyCombo(combo: KeyCombo): string {
  const isMac = isMacLikePlatform();
  const parts = combo.split("+").filter(Boolean);
  const mapped = parts.map((p) => {
    if (p === "Mod") return isMac ? "Cmd" : "Ctrl";
    if (p === "Meta") return isMac ? "Cmd" : "Win";
    if (p === "Alt") return isMac ? "Opt" : "Alt";
    return p;
  });
  return mapped.join("+");
}

export function isEditableElement(el: Element | null): boolean {
  if (!el) return false;
  const tag = el.tagName;
  if (tag === "TEXTAREA" || tag === "SELECT") return true;
  if (tag === "INPUT") {
    const input = el as HTMLInputElement;
    const type = (input.getAttribute("type") || "text").toLowerCase();
    return !["checkbox", "radio", "button", "submit", "reset"].includes(type);
  }
  if ((el as HTMLElement).isContentEditable) return true;
  return false;
}

/**
 * The text-editing undo chords must stay
 * LOCAL to the focused field. Mod+Z / Mod+Shift+Z / Mod+Y inside an editable
 * element previously fell through to the command system, which ran a backend
 * `project_undo`/`project_redo` AND `preventDefault`-ed the webview's own
 * text undo — native text undo was unreachable everywhere in the app, and a
 * typo fix in a yaw/FoV/path field reverted an unrelated earlier project
 * edit (then PtNumberField's blur commit re-applied the stale draft).
 *
 * Only the undo chords route to the webview here; copy/paste/select chords
 * (Mod+A/X/C/V) keep flowing to the command system unchanged.
 */
function isTextUndoChord(e: KeyboardEvent): boolean {
  if (!(e.metaKey || e.ctrlKey)) return false;
  const key = e.key.toLowerCase();
  return key === "z" || key === "y";
}

export function shouldIgnoreGlobalShortcut(e: KeyboardEvent): boolean {
  // Let browser/system handle IME composition.
  if ((e as ComposingKeyboardEvent).isComposing) return true;

  const target =
    (e.target instanceof Element ? e.target : null) ??
    (document.activeElement instanceof Element ? document.activeElement : null);
  if (!isEditableElement(target)) return false;

  // Allow common chorded shortcuts inside inputs.
  if (e.key === "Escape") return false;
  // Text-undo chords: the webview's own (local) undo/redo handles them.
  if (isTextUndoChord(e)) return true;
  if (e.metaKey || e.ctrlKey) return false;

  // Avoid interfering with typing and option/alt-key input methods.
  return true;
}

/**
 * the native menu routes Edit ▸ Undo/Redo through `menu://command`
 * (`cmd/edit.undo` / `cmd/edit.redo` — plain MenuItems with CmdOrCtrl+Z
 * accelerators, so macOS catches the chord BEFORE the webview whatever the
 * focus). While a text/number field has focus those events must edit the
 * FIELD, not the project history: try the webview's own text undo/redo via
 * `document.execCommand` (deprecated but fully supported by WKWebView for
 * form fields) and never fall through to `project_undo`/`project_redo`.
 *
 * Returns true when the event was consumed locally and the command must not
 * run. A false execCommand result (empty field undo stack) still counts as
 * consumed: routing to project undo would be worse than a no-op.
 */
export function routeNativeEditUndoToEditable(commandId: string): boolean {
  if (commandId !== "edit.undo" && commandId !== "edit.redo") return false;
  const active = document.activeElement;
  if (!isEditableElement(active)) return false;
  const kind = commandId === "edit.undo" ? "undo" : "redo";
  try {
    const focused = active as HTMLElement | null;
    focused?.focus();
    document.execCommand(kind);
  } catch {
    // execCommand is unavailable or rejected: the chord is still consumed —
    // project undo behind a focused field is the failure mode we are fixing.
  }
  return true;
}
