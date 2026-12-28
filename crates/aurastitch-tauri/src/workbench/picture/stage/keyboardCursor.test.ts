import { describe, expect, it } from "vite-plus/test";
import { KeyboardCursor } from "./keyboardCursor";

const plain = { shiftKey: false, metaKey: false, ctrlKey: false, altKey: false, repeat: false };

function cursorWithLog() {
  const log: string[] = [];
  const at = (name: string) => (x: number, y: number) => void log.push(`${name} ${x} ${y}`);
  const cursor = new KeyboardCursor({
    size: () => ({ width: 1000, height: 500 }),
    moved: at("moved"),
    click: at("click"),
    begin: at("begin"),
    extend: at("extend"),
    end: () => void log.push("end"),
  });
  const press = (key: string, more: Partial<typeof plain> = {}) =>
    cursor.keyDown({ ...plain, ...more, key });
  return { cursor, log, press };
}

describe("KeyboardCursor", () => {
  it("starts in the middle, moves by a hundredth, and by a tenth of that with Shift", () => {
    const { log, press } = cursorWithLog();
    press("ArrowRight");
    press("ArrowUp", { shiftKey: true });
    press("Enter");
    expect(log).toEqual(["moved 510 250", "moved 510 249", "click 510 249"]);
  });

  it("goes on from the place of the last click and stays inside", () => {
    const { cursor, log, press } = cursorWithLog();
    cursor.put(5, 498);
    press("ArrowLeft");
    press("ArrowDown");
    expect(log).toEqual(["moved 0 498", "moved 0 500"]);
  });

  it("draws one line while Space is held", () => {
    const { cursor, log, press } = cursorWithLog();
    press(" ");
    press(" ", { repeat: true });
    press("ArrowRight");
    press("Enter");
    expect(cursor.keyUp(" ")).toBe(true);
    expect(log).toEqual(["begin 500 250", "moved 510 250", "extend 510 250", "end"]);
    cursor.stop();
    expect(log).toHaveLength(4);
  });

  it("leaves other keys and shortcuts alone", () => {
    const { log, press } = cursorWithLog();
    expect(press("Escape")).toBe(false);
    expect(press("ArrowRight", { metaKey: true })).toBe(false);
    expect(log).toEqual([]);
  });
});
