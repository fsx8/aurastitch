/**
 * Keyboard/text undo routing.
 *
 * Mod+Z / Mod+Shift+Z / Mod+Y inside a focused text or number field must do
 * LOCAL text undo, not project undo — previously `shouldIgnoreGlobalShortcut`
 * let every chord through to the command system (which `preventDefault`-ed
 * the webview's text undo and ran `project_undo`), and the native menu's
 * Cmd+Z accelerator (`cmd/edit.undo`) ran project undo whatever the focus.
 *
 * Copy/paste/select chords (Mod+A/X/C/V) are deliberately NOT touched: they
 * keep flowing to the command system as before.
 */

import { describe, expect, it, vi } from "vite-plus/test";
import { routeNativeEditUndoToEditable, shouldIgnoreGlobalShortcut } from "./keys";

function editable(target: Element): KeyboardEvent {
  return {
    key: "z",
    metaKey: true,
    ctrlKey: false,
    target,
  } as unknown as KeyboardEvent;
}

function focusable(tag: "input" | "textarea" | "div" | "select"): HTMLElement {
  const el = document.createElement(tag);
  if (tag === "input") el.setAttribute("type", "text");
  if (tag === "div") (el as unknown as { isContentEditable: boolean }).isContentEditable = true;
  document.body.appendChild(el);
  return el;
}

/** jsdom has no execCommand at all; install a stub so the routing path (and
 * the spy assertions) can run. Restore in each test's finally block. */
function stubExecCommand() {
  const stub = vi.fn(() => true);
  (document as unknown as { execCommand: unknown }).execCommand = stub;
  return stub;
}

function unstubExecCommand(): void {
  delete (document as unknown as { execCommand?: unknown }).execCommand;
}

describe("shouldIgnoreGlobalShortcut: text-undo chords stay local", () => {
  it("ignores Mod+Z inside a focused input (webview text undo handles it)", () => {
    const target = focusable("input");
    expect(shouldIgnoreGlobalShortcut(editable(target))).toBe(true);
  });

  it("ignores Mod+Shift+Z and Mod+Y inside editables (redo chords too)", () => {
    const input = focusable("input");
    expect(
      shouldIgnoreGlobalShortcut({
        ...editable(input),
        key: "Z",
        shiftKey: true,
      } as unknown as KeyboardEvent),
    ).toBe(true);
    const textarea = focusable("textarea");
    expect(
      shouldIgnoreGlobalShortcut({ ...editable(textarea), key: "y" } as unknown as KeyboardEvent),
    ).toBe(true);
  });

  it("ignores the chords inside contenteditable and select targets", () => {
    const editableDiv = focusable("div");
    expect(shouldIgnoreGlobalShortcut(editable(editableDiv))).toBe(true);
    const select = focusable("select");
    expect(shouldIgnoreGlobalShortcut(editable(select))).toBe(true);
  });

  it("still lets copy/paste/select chords through (Mod+A/X/C/V unchanged)", () => {
    const target = focusable("input");
    for (const key of ["a", "x", "c", "v"]) {
      expect(
        shouldIgnoreGlobalShortcut({ ...editable(target), key } as unknown as KeyboardEvent),
      ).toBe(false);
    }
  });

  it("still lets other command chords through (Mod+S unchanged)", () => {
    const target = focusable("input");
    expect(
      shouldIgnoreGlobalShortcut({ ...editable(target), key: "s" } as unknown as KeyboardEvent),
    ).toBe(false);
  });

  it("project undo still runs when NO editable has focus (unchanged)", () => {
    const body = document.body;
    expect(
      shouldIgnoreGlobalShortcut({ ...editable(body), target: body } as unknown as KeyboardEvent),
    ).toBe(false);
  });

  it("Escape in an editable still reaches the command system (unchanged)", () => {
    const target = focusable("input");
    expect(
      shouldIgnoreGlobalShortcut({
        ...editable(target),
        key: "Escape",
        metaKey: false,
      } as unknown as KeyboardEvent),
    ).toBe(false);
  });

  it("plain typing in an editable stays ignored (unchanged)", () => {
    const target = focusable("input");
    expect(
      shouldIgnoreGlobalShortcut({
        key: "k",
        metaKey: false,
        ctrlKey: false,
        target,
      } as unknown as KeyboardEvent),
    ).toBe(true);
  });
});

describe("routeNativeEditUndoToEditable: the native Edit menu stays local", () => {
  it("consumes edit.undo while a field is focused and calls the webview text undo", () => {
    const input = focusable("input");
    input.focus();
    const execCommand = stubExecCommand();
    try {
      expect(routeNativeEditUndoToEditable("edit.undo")).toBe(true);
      expect(execCommand).toHaveBeenCalledWith("undo");
    } finally {
      unstubExecCommand();
      input.remove();
    }
  });

  it("consumes edit.redo while a field is focused", () => {
    const textarea = focusable("textarea");
    textarea.focus();
    const execCommand = stubExecCommand();
    try {
      expect(routeNativeEditUndoToEditable("edit.redo")).toBe(true);
      expect(execCommand).toHaveBeenCalledWith("redo");
    } finally {
      unstubExecCommand();
      textarea.remove();
    }
  });

  it("routes to the project command when no editable has focus", () => {
    (document.activeElement as HTMLElement | null)?.blur?.();
    expect(routeNativeEditUndoToEditable("edit.undo")).toBe(false);
    expect(routeNativeEditUndoToEditable("edit.redo")).toBe(false);
  });

  it("never touches other commands even when an editable has focus", () => {
    const input = focusable("input");
    input.focus();
    const execCommand = stubExecCommand();
    try {
      expect(routeNativeEditUndoToEditable("project.save")).toBe(false);
      expect(execCommand).not.toHaveBeenCalled();
    } finally {
      unstubExecCommand();
      input.remove();
    }
  });

  it("consumes the chord even when execCommand is unavailable (never project undo)", () => {
    const input = focusable("input");
    input.focus();
    // No execCommand stub: the call throws — the routing must still consume
    // the event (a project undo behind a focused field is the failure mode).
    try {
      expect(routeNativeEditUndoToEditable("edit.undo")).toBe(true);
    } finally {
      input.remove();
    }
  });
});
