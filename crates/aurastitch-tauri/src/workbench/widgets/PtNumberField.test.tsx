import { fireEvent, render, screen } from "@testing-library/react";
import React from "react";
import { describe, expect, it, vi } from "vite-plus/test";
import { PtNumberField, formatPtNumber } from "./PtNumberField";

describe("PtNumberField (full-precision editing)", () => {
  it("does not commit untouched fields or restore a value changed by undo", () => {
    const onCommit = vi.fn();
    const { rerender } = render(<PtNumberField label="Value" value={10} onCommit={onCommit} />);
    const input = screen.getByLabelText("Value");
    fireEvent.focus(input);
    fireEvent.blur(input);
    expect(onCommit).not.toHaveBeenCalled();
    fireEvent.focus(input);
    rerender(<PtNumberField label="Value" value={7} onCommit={onCommit} />);
    fireEvent.blur(input);
    expect(onCommit).not.toHaveBeenCalled();
    expect(input).toHaveValue(formatPtNumber(7));
  });

  it("keeps a stepped value unformatted for subsequent typing", () => {
    const onCommit = vi.fn();
    render(<PtNumberField label="Value" value={5500} step={100} onCommit={onCommit} />);
    const input = screen.getByLabelText("Value");
    fireEvent.focus(input);
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(input).toHaveValue("5600");
    fireEvent.blur(input);
    expect(onCommit).toHaveBeenCalledTimes(1);
  });

  it("shows the raw draft verbatim while editing — no rounding, no reformatting", () => {
    render(<PtNumberField label="Focal length" value={50} onCommit={() => {}} />);
    const input = screen.getByLabelText("Focal length") as HTMLInputElement;

    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "3.141592653589793" } });

    expect(input.value).toBe("3.141592653589793");
  });

  it("commits the full-precision value on Enter", () => {
    const onCommit = vi.fn();
    render(<PtNumberField label="Value" value={1} onCommit={onCommit} />);
    const input = screen.getByLabelText("Value") as HTMLInputElement;

    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "2.718281828459045" } });
    fireEvent.keyDown(input, { key: "Enter" });

    expect(onCommit).toHaveBeenCalledWith(2.718281828459045);
  });

  it("commits on blur and reverts an unparseable draft", () => {
    const onCommit = vi.fn();
    render(<PtNumberField label="Value" value={4} onCommit={onCommit} />);
    const input = screen.getByLabelText("Value") as HTMLInputElement;

    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "8.125" } });
    fireEvent.blur(input);
    expect(onCommit).toHaveBeenCalledWith(8.125);

    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "not-a-number" } });
    fireEvent.blur(input);
    expect(onCommit).toHaveBeenCalledTimes(1);
    expect((input as HTMLInputElement).value).toBe(formatPtNumber(4));
  });

  it("Escape reverts to the committed value without committing", () => {
    const onCommit = vi.fn();
    render(<PtNumberField label="Value" value={10} onCommit={onCommit} />);
    const input = screen.getByLabelText("Value") as HTMLInputElement;

    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "99.999999" } });
    fireEvent.keyDown(input, { key: "Escape" });

    expect(onCommit).not.toHaveBeenCalled();
    expect((input as HTMLInputElement).value).toBe(formatPtNumber(10));
  });

  it("arrow keys step from the draft and commit immediately", () => {
    const onCommit = vi.fn();
    render(<PtNumberField label="Value" value={5} onCommit={onCommit} step={0.5} min={0} />);
    const input = screen.getByLabelText("Value") as HTMLInputElement;

    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "5" } });
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(onCommit).toHaveBeenLastCalledWith(5.5);

    fireEvent.change(input, { target: { value: "0.2" } });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(onCommit).toHaveBeenLastCalledWith(0);
  });

  it("renders the not-focused value through the locale formatter", () => {
    render(<PtNumberField label="Value" value={1234.5} onCommit={() => {}} />);
    const input = screen.getByLabelText("Value") as HTMLInputElement;
    expect(input.value).toBe(formatPtNumber(1234.5));
    expect(input.value).not.toBe("");
  });
});
