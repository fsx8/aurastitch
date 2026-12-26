import { fireEvent, render, screen } from "@testing-library/react";
import React from "react";
import { describe, expect, it, vi } from "vite-plus/test";
import { DEFAULT_PARALLAX_SETTINGS } from "./parallax";
import { ParallaxPlanesSection } from "./ParallaxPlanesSection";

function PlanesHarness(props: { onOpenRectDialog?: (planeIndex: number) => void }) {
  const [parallaxDraft, setParallaxDraft] = React.useState(DEFAULT_PARALLAX_SETTINGS);

  return (
    <ParallaxPlanesSection
      parallaxDraft={parallaxDraft}
      setParallaxDraft={setParallaxDraft}
      onOpenRectDialog={props.onOpenRectDialog ?? (() => {})}
      onSave={() => {}}
    />
  );
}

describe("ParallaxPlanesSection", () => {
  it("adds a plane and a full-frame region", () => {
    render(<PlanesHarness />);

    expect(screen.getByText("(no planes)")).toBeInTheDocument();
    fireEvent.click(screen.getByLabelText("parallax-add-plane"));
    fireEvent.click(screen.getByLabelText("parallax-plane-add-full-0"));

    expect(screen.getByText("Regions: 1")).toBeInTheDocument();
    expect(screen.getByText("poly[4]")).toBeInTheDocument();
  });

  it("delegates custom rect creation to the dialog opener", () => {
    const onOpenRectDialog = vi.fn();
    render(<PlanesHarness onOpenRectDialog={onOpenRectDialog} />);

    fireEvent.click(screen.getByLabelText("parallax-add-plane"));
    fireEvent.click(screen.getByLabelText("parallax-plane-add-rect-0"));

    expect(onOpenRectDialog).toHaveBeenCalledWith(0);
  });
});
