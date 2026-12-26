import { fireEvent, render, screen } from "@testing-library/react";
import React from "react";
import { describe, expect, it } from "vite-plus/test";
import { DEFAULT_PARALLAX_SETTINGS } from "./parallax";
import { ParallaxConfigSection } from "./ParallaxConfigSection";

function ConfigHarness() {
  const [parallaxDraft, setParallaxDraft] = React.useState(DEFAULT_PARALLAX_SETTINGS);

  return (
    <ParallaxConfigSection parallaxDraft={parallaxDraft} setParallaxDraft={setParallaxDraft} />
  );
}

describe("ParallaxConfigSection", () => {
  it("reveals depth hint controls when enabled", () => {
    render(<ConfigHarness />);

    expect(screen.queryByLabelText("parallax-depth-hints-res-scale")).not.toBeInTheDocument();
    fireEvent.click(screen.getByLabelText("parallax-depth-hints-enabled"));

    expect(screen.getByLabelText("parallax-depth-hints-res-scale")).toBeInTheDocument();
    expect(screen.getByLabelText("parallax-depth-hints-conf-min")).toBeInTheDocument();
    expect(screen.getByLabelText("parallax-depth-hints-max-images")).toBeInTheDocument();
  });
});
