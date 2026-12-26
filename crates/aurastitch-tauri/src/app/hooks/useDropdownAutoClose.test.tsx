import { fireEvent, render } from "@testing-library/react";
import React from "react";
import { describe, expect, it } from "vite-plus/test";
import { useDropdownAutoClose } from "./useDropdownAutoClose";

function Harness() {
  useDropdownAutoClose();
  return (
    <div>
      <details open className="dropdown" data-testid="menu-a">
        <summary>Menu A</summary>
        <div data-testid="menu-a-item">item</div>
      </details>
      <details open className="dropdown" data-testid="menu-b">
        <summary>Menu B</summary>
        <div>item</div>
      </details>
      <details open className="as-editor-dropdown" data-testid="panel-c">
        <summary>Panel C</summary>
        <div>control</div>
      </details>
      {/* Plain disclosures (frame inventory, support sections) must not be
          managed by the hook. */}
      <details open data-testid="plain">
        <summary>Plain section</summary>
        <div>content</div>
      </details>
    </div>
  );
}

describe("useDropdownAutoClose", () => {
  it("closes managed dropdowns on outside click and keeps plain disclosures", () => {
    const { getByTestId } = render(<Harness />);
    fireEvent.click(document.body);
    expect(getByTestId("menu-a").hasAttribute("open")).toBe(false);
    expect(getByTestId("menu-b").hasAttribute("open")).toBe(false);
    expect(getByTestId("panel-c").hasAttribute("open")).toBe(false);
    expect(getByTestId("plain").hasAttribute("open")).toBe(true);
  });

  it("keeps a dropdown open when the click lands inside it", () => {
    const { getByTestId } = render(<Harness />);
    fireEvent.click(getByTestId("menu-a-item"));
    expect(getByTestId("menu-a").hasAttribute("open")).toBe(true);
    // Menus never stack: the others close.
    expect(getByTestId("menu-b").hasAttribute("open")).toBe(false);
    expect(getByTestId("panel-c").hasAttribute("open")).toBe(false);
  });

  it("closes all managed dropdowns on Escape", () => {
    const { getByTestId } = render(<Harness />);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(getByTestId("menu-a").hasAttribute("open")).toBe(false);
    expect(getByTestId("menu-b").hasAttribute("open")).toBe(false);
    expect(getByTestId("panel-c").hasAttribute("open")).toBe(false);
    expect(getByTestId("plain").hasAttribute("open")).toBe(true);
  });
});
