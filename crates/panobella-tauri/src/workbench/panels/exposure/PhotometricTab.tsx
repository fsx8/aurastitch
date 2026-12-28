import React from "react";
import type {
  PanobellaProjectV1,
  PhotometricSettingsV1,
  ProjectOptimizeV1,
} from "../../../app/types";
import { HelpButton } from "../../../help/HelpButton";
import { useTr } from "../../../i18n";
import { cn } from "../../../lib/ui";
import { RawPreprocessSection } from "./photometric/RawPreprocessSection";
import { SeamPlacementSection } from "./photometric/SeamPlacementSection";
import {
  BlendingSection,
  BundleAdjustmentSection,
  ExposureSection,
  HdrWorkflowSection,
  MaskingBehaviorSection,
  RollingShutterSection,
  VignettingSection,
  WhiteBalanceSection,
} from "./photometric/sections";
import { type DraftSetter, type OptimizeSetter } from "./photometric/sections";

type PhotometricTabProps = {
  embedded?: boolean;
  hideTitle?: boolean;
  project: PanobellaProjectV1;
  draft: PhotometricSettingsV1;
  setDraft: DraftSetter;
  optDraft: ProjectOptimizeV1;
  setOptDraft: OptimizeSetter;
  onHelp: () => void;
  onSave: () => void | Promise<void>;
  onAutoDetectBrackets: () => void | Promise<void>;
};

export function PhotometricTab({
  embedded = false,
  hideTitle = false,
  project,
  draft,
  setDraft,
  optDraft,
  setOptDraft,
  onHelp,
  onSave,
  onAutoDetectBrackets,
}: PhotometricTabProps) {
  const tr = useTr();

  return (
    <>
      {!hideTitle ? (
        <>
          <div className="flex items-center justify-between gap-2.5">
            <h2
              className={cn(
                "m-0 font-semibold text-base-content",
                embedded ? "text-lg" : "text-2xl",
              )}
            >
              Photometric &amp; Seam Settings
            </h2>
            {!embedded ? (
              <HelpButton
                onClick={onHelp}
                label={tr("Help: {topic}", { topic: tr("Photometric") })}
              />
            ) : null}
          </div>
          {embedded ? (
            <div className="text-base-content/60 mb-3 text-sm">
              {tr("Exposure, white balance, seams, and solve-adjacent optimization settings.")}
            </div>
          ) : null}
        </>
      ) : null}

      <div className={cn("flex flex-col gap-4 pb-2", embedded ? "" : "max-w-2xl pb-10")}>
        <ExposureSection draft={draft} setDraft={setDraft} images={project.images} />
        <WhiteBalanceSection draft={draft} setDraft={setDraft} />
        <HdrWorkflowSection
          draft={draft}
          setDraft={setDraft}
          onAutoDetectBrackets={() => void onAutoDetectBrackets()}
        />
        <RawPreprocessSection draft={draft} setDraft={setDraft} />
        <VignettingSection
          draft={draft}
          setDraft={setDraft}
          optDraft={optDraft}
          setOptDraft={setOptDraft}
          lensGroups={project.lens_groups ?? []}
        />
        <BlendingSection draft={draft} setDraft={setDraft} />
        <SeamPlacementSection draft={draft} setDraft={setDraft} />
        <MaskingBehaviorSection draft={draft} setDraft={setDraft} />
        <BundleAdjustmentSection optDraft={optDraft} setOptDraft={setOptDraft} />
        <RollingShutterSection optDraft={optDraft} setOptDraft={setOptDraft} />

        <button
          className={cn("btn btn-primary", embedded ? "w-full" : "self-start")}
          onClick={() => void onSave()}
        >
          Apply Photometric Settings
        </button>
      </div>
    </>
  );
}
