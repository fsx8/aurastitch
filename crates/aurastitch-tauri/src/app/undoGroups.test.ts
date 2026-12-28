import { beforeEach, describe, expect, it } from "vite-plus/test";
import { insideUndoGroup, noteUndoCounts, rememberUndoGroup } from "./undoGroups";

const at = (undo_len: number, redo_len = 0) => ({ undo_len, redo_len });

/** Presses undo or redo once and answers where it stops. */
function press(from: { undo_len: number; redo_len: number }, step: -1 | 1) {
  let now = from;
  do {
    now = at(now.undo_len + step, now.redo_len - step);
    noteUndoCounts(now, true);
  } while (insideUndoGroup(now));
  return now;
}

describe("undo groups", () => {
  beforeEach(() => {
    noteUndoCounts(at(1));
    noteUndoCounts(at(0));
    noteUndoCounts(at(3));
  });

  it("undoes and redoes the steps of a gesture together", () => {
    rememberUndoGroup(at(3), at(7));
    expect(press(at(7), -1)).toEqual(at(3, 4));
    expect(press(at(3, 4), -1)).toEqual(at(2, 5));
    expect(press(at(2, 5), 1)).toEqual(at(3, 4));
    expect(press(at(3, 4), 1)).toEqual(at(7, 0));
  });

  it("goes on with a gesture that is not finished", () => {
    rememberUndoGroup(at(3), at(5));
    rememberUndoGroup(at(4), at(6));
    expect(press(at(6), -1)).toEqual(at(3, 3));
  });

  it("forgets a gesture that a new edit replaced", () => {
    rememberUndoGroup(at(3), at(5));
    press(at(5), -1);
    for (const undoLen of [4, 5, 6]) noteUndoCounts(at(undoLen));
    expect(press(at(5), -1)).toEqual(at(4, 1));
  });

  it("forgets everything with another project and at the limit", () => {
    rememberUndoGroup(at(3), at(5));
    noteUndoCounts(at(0));
    expect(insideUndoGroup(at(4))).toBe(false);
    rememberUndoGroup(at(46), at(50));
    expect(insideUndoGroup(at(48))).toBe(false);
  });
});
