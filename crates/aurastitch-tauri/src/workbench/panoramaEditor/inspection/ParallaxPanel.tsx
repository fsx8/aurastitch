import React from "react";
import type { ParallaxSettingsV1 } from "../../../app/types";
import { ParallaxConfigSection } from "./ParallaxConfigSection";
import { ParallaxPlanesSection } from "./ParallaxPlanesSection";

type ParallaxPanelProps = {
  simpleMode: boolean;
  parallaxDraft: ParallaxSettingsV1;
  setParallaxDraft: React.Dispatch<React.SetStateAction<ParallaxSettingsV1>>;
  onOpenRectDialog: (planeIndex: number) => void;
  onSave: () => void;
};

export function ParallaxPanel({
  simpleMode,
  parallaxDraft,
  setParallaxDraft,
  onOpenRectDialog,
  onSave,
}: ParallaxPanelProps) {
  if (simpleMode) return null;

  return (
    <div className="mt-3 rounded-box border border-base-300 p-2.5">
      <div
        className="mb-1.5 text-sm font-bold"
        title="Optional depth-/plane-aware sampling to reduce parallax artifacts when camera translations are present."
      >
        Parallax
      </div>
      <ParallaxConfigSection parallaxDraft={parallaxDraft} setParallaxDraft={setParallaxDraft} />

      <ParallaxPlanesSection
        parallaxDraft={parallaxDraft}
        setParallaxDraft={setParallaxDraft}
        onOpenRectDialog={onOpenRectDialog}
        onSave={onSave}
      />
    </div>
  );
}
