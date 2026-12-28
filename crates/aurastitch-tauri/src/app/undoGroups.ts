/** Some gestures need several commands, and every command is one undo step in
 * the backend. The steps of one gesture are remembered here, so undo and redo
 * pass over them together. */

import { appInvoke } from "../runtime";
import type { ProjectStateResponse } from "./types";

type UndoCounts = { undo_len: number; redo_len: number };

/** The backend keeps this many steps; from there on the counts stand still. */
const LIMIT = 50;

let groups: Array<{ from: number; to: number }> = [];
let seen: UndoCounts = { undo_len: 0, redo_len: 0 };

/** The steps after `before` up to `after` are one gesture. One that begins in
 * the middle of another goes on with it. */
export function rememberUndoGroup(before: UndoCounts, after: UndoCounts): void {
  noteUndoCounts(after);
  if (after.undo_len >= LIMIT || after.undo_len - before.undo_len < 2) return;
  const open = groups.find((group) => group.from < before.undo_len && before.undo_len < group.to);
  groups = groups.filter((group) => group.to <= before.undo_len);
  groups.push({ from: open?.from ?? before.undo_len, to: after.undo_len });
}

/** Call it with every new project state: an edit after an undo overwrites the
 * steps above it. `moved` says that undo or redo led here. */
export function noteUndoCounts(counts: UndoCounts | undefined, moved = false): void {
  if (!counts) return;
  const { undo_len, redo_len } = counts;
  if (undo_len === seen.undo_len && redo_len === seen.redo_len) return;
  if (undo_len >= LIMIT) groups = [];
  else if (!moved) {
    const top = seen.undo_len;
    groups = undo_len > top ? groups.filter((group) => group.to <= top) : [];
  }
  seen = { undo_len, redo_len };
}

/** True between the first and the last step of a gesture. */
export function insideUndoGroup(counts: UndoCounts | undefined): boolean {
  if (!counts) return false;
  return groups.some((group) => group.from < counts.undo_len && counts.undo_len < group.to);
}

/** One undo or redo as the user sees it. */
export async function stepHistory(
  command: "project_undo" | "project_redo",
): Promise<ProjectStateResponse> {
  for (;;) {
    const state = await appInvoke<ProjectStateResponse>(command);
    noteUndoCounts(state.undo, true);
    const more = command === "project_undo" ? state.undo?.can_undo : state.undo?.can_redo;
    if (!more || !insideUndoGroup(state.undo)) return state;
  }
}
