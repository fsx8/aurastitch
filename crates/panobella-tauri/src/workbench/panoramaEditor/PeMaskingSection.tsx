/**
 * Masking rehost inside the PE: the mask brush + smart-mask
 * suggestion tools, mounted from the retired MaskingTab surface (chrome
 * retired with it; the tools and the `mask_*` IPC are unchanged).
 */

import React from "react";
import { usePreviewUrlSlot } from "../../app/hooks/usePreviewUrlSlot";
import type {
  PanobellaProjectV1,
  ExclusionRectV1,
  ProjectImageV1,
  ProjectStateResponse,
} from "../../app/types";
import { useTr } from "../../i18n";
import { errorMessage } from "../../lib/errors";
import { appInvoke, appPreviewImage } from "../../runtime";
import { MaskCanvas } from "./masking/MaskCanvas";
import { MaskingControls } from "./masking/MaskingControls";
import { MaskSuggestionPanel } from "./masking/MaskSuggestionPanel";

type MaskSuggestionOverlayMeta = {
  mask_present?: boolean;
};

export function MaskingPeSection(props: {
  projectState: ProjectStateResponse;
  onApplyState: (state: ProjectStateResponse) => void;
  onError: (message: string) => void;
}) {
  const tr = useTr();
  const images = props.projectState.project.images;
  const [selectedId, setSelectedId] = React.useState<number | null>(
    images.length > 0 ? images[0].id : null,
  );
  const [brushSize, setBrushSize] = React.useState(20);
  const [brushHardness, setBrushHardness] = React.useState(0.5);
  const [brushChannel, setBrushChannel] = React.useState<0 | 1>(0);
  const [brushValue, setBrushValue] = React.useState(255);
  const [maskOpacity, setMaskOpacity] = React.useState(0.6);
  const [suggestKind, setSuggestKind] = React.useState<"deghost_exclude" | "semantic">(
    "deghost_exclude",
  );
  const { url: suggestOverlayUrl, assign: assignSuggestOverlayUrl } = usePreviewUrlSlot();
  const [suggestMaskPresent, setSuggestMaskPresent] = React.useState(false);
  const [showSuggestion, setShowSuggestion] = React.useState(false);
  const [suggestApplyMode, setSuggestApplyMode] = React.useState<"merge_max" | "replace">(
    "merge_max",
  );
  const [ghostThreshold, setGhostThreshold] = React.useState(0.7);
  const [devRatio, setDevRatio] = React.useState(0.5);
  const [semanticPluginIds, setSemanticPluginIds] = React.useState<string[]>([]);
  const [semanticPluginId, setSemanticPluginId] = React.useState("semantic:empty-v1");

  const selectedImage: ProjectImageV1 | null =
    selectedId !== null ? (images.find((image) => image.id === selectedId) ?? null) : null;
  const cpAssist = (props.projectState.project as PanobellaProjectV1).control_point_assistant;
  const cpRectsForSelected: ExclusionRectV1[] = selectedImage
    ? (cpAssist?.exclusion_rects?.[selectedImage.id] ?? [])
    : [];

  React.useEffect(() => {
    let active = true;
    appInvoke<string[]>("mask_suggest_semantic_plugin_ids")
      .then((ids) => {
        if (!active) return;
        setSemanticPluginIds(ids);
        setSemanticPluginId((current) =>
          ids.length > 0 && !ids.includes(current) ? ids[0] : current,
        );
      })
      .catch(() => {
        // Semantic suggestions stay empty without the plugin ids.
      });
    return () => {
      active = false;
    };
  }, []);

  const runMaskAction = React.useCallback(
    async (command: string, payload: Record<string, unknown>) => {
      try {
        const state = await appInvoke<ProjectStateResponse>(command, payload);
        props.onApplyState(state);
      } catch (error) {
        props.onError(errorMessage(error));
      }
    },
    [props],
  );

  if (images.length === 0) {
    return <div className="pe-disclosure">{tr("No images to mask yet.")}</div>;
  }

  return (
    <div data-testid="pe-masking-section">
      <MaskingControls
        images={images}
        selectedId={selectedId}
        setSelectedId={setSelectedId}
        brushSize={brushSize}
        setBrushSize={setBrushSize}
        brushHardness={brushHardness}
        setBrushHardness={setBrushHardness}
        brushChannel={brushChannel}
        setBrushChannel={setBrushChannel}
        brushValue={brushValue}
        setBrushValue={setBrushValue}
        maskOpacity={maskOpacity}
        setMaskOpacity={setMaskOpacity}
        controlPointAssistant={cpAssist}
        selectedImage={selectedImage}
        exclusionRects={cpRectsForSelected}
        onSetControlPointAssistant={async (patch) => {
          try {
            const state = await appInvoke<ProjectStateResponse>(
              "project_set_control_point_assistant",
              {
                exclude_from_mask_red: patch.exclude_from_mask_red,
                mask_red_threshold: patch.mask_red_threshold,
                missing_pairs_cap: null,
                sensitivity_preset: patch.sensitivity_preset,
                generator_plugin: null,
              },
            );
            props.onApplyState(state);
          } catch (error) {
            props.onError(errorMessage(error));
          }
        }}
        onClearRects={async () => {
          if (selectedImage)
            await runMaskAction("project_clear_cp_exclusion_rects", { image_id: selectedImage.id });
        }}
        onRemoveRect={async (index) => {
          if (selectedImage)
            await runMaskAction("project_remove_cp_exclusion_rect", {
              image_id: selectedImage.id,
              idx: index,
            });
        }}
        onClearMask={async () => {
          if (selectedId !== null) await runMaskAction("mask_clear", { image_id: selectedId });
        }}
        onInvertExclude={async () => {
          if (selectedId !== null)
            await runMaskAction("mask_invert_exclude", { image_id: selectedId });
        }}
      />

      <MaskSuggestionPanel
        selectedId={selectedId}
        suggestKind={suggestKind}
        setSuggestKind={(value) => {
          assignSuggestOverlayUrl(null);
          setSuggestKind(value);
        }}
        semanticPluginIds={semanticPluginIds}
        semanticPluginId={semanticPluginId}
        setSemanticPluginId={(value) => {
          assignSuggestOverlayUrl(null);
          setSemanticPluginId(value);
        }}
        suggestApplyMode={suggestApplyMode}
        setSuggestApplyMode={setSuggestApplyMode}
        ghostThreshold={ghostThreshold}
        setGhostThreshold={setGhostThreshold}
        devRatio={devRatio}
        setDevRatio={setDevRatio}
        suggestOverlayUrl={suggestOverlayUrl}
        suggestMaskPresent={suggestMaskPresent}
        showSuggestion={showSuggestion}
        setShowSuggestion={setShowSuggestion}
        onPreviewSuggestion={async () => {
          if (selectedId === null) return;
          try {
            if (suggestKind === "deghost_exclude") {
              const response = await appPreviewImage<MaskSuggestionOverlayMeta>(
                "mask_suggest_deghost_exclude_get_overlay",
                {
                  image_id: selectedId,
                  opacity: maskOpacity,
                  ghost_threshold: ghostThreshold,
                  dev_threshold_ratio: devRatio,
                },
              );
              assignSuggestOverlayUrl(response.url);
              setSuggestMaskPresent(!!response.mask_present);
              setShowSuggestion(true);
              return;
            }
            const response = await appPreviewImage<MaskSuggestionOverlayMeta>(
              "mask_suggest_semantic_get_overlay",
              { image_id: selectedId, plugin_id: semanticPluginId, opacity: maskOpacity },
            );
            assignSuggestOverlayUrl(response.url);
            setSuggestMaskPresent(!!response.mask_present);
            setShowSuggestion(true);
          } catch (error) {
            props.onError(errorMessage(error));
          }
        }}
        onApplyToSelected={async () => {
          if (selectedId === null) return;
          await runMaskAction("mask_suggest_apply", {
            image_id: selectedId,
            kind: suggestKind,
            plugin_id: suggestKind === "semantic" ? semanticPluginId : null,
            apply_mode: suggestApplyMode,
            ghost_threshold: suggestKind === "deghost_exclude" ? ghostThreshold : null,
            dev_threshold_ratio: suggestKind === "deghost_exclude" ? devRatio : null,
          });
          assignSuggestOverlayUrl(null);
          setShowSuggestion(false);
        }}
        onApplyToLensGroup={async () => {
          if (selectedId === null) return;
          await runMaskAction("mask_suggest_apply_lens_group", {
            image_id: selectedId,
            kind: suggestKind,
            plugin_id: suggestKind === "semantic" ? semanticPluginId : null,
            apply_mode: suggestApplyMode,
            ghost_threshold: suggestKind === "deghost_exclude" ? ghostThreshold : null,
            dev_threshold_ratio: suggestKind === "deghost_exclude" ? devRatio : null,
          });
          assignSuggestOverlayUrl(null);
          setShowSuggestion(false);
        }}
        onApplyToAllEnabled={async () => {
          await runMaskAction("mask_suggest_apply_all", {
            kind: suggestKind,
            plugin_id: suggestKind === "semantic" ? semanticPluginId : null,
            apply_mode: suggestApplyMode,
            ghost_threshold: suggestKind === "deghost_exclude" ? ghostThreshold : null,
            dev_threshold_ratio: suggestKind === "deghost_exclude" ? devRatio : null,
          });
          assignSuggestOverlayUrl(null);
          setShowSuggestion(false);
        }}
      />

      {selectedImage ? (
        <MaskCanvas
          key={`${selectedImage.id}:${selectedImage.image.path}`}
          imageId={selectedImage.id}
          imagePath={selectedImage.image.path}
          brushSize={brushSize}
          brushHardness={brushHardness}
          brushChannel={brushChannel}
          brushValue={brushValue}
          opacity={maskOpacity}
          maskAssetPath={
            props.projectState.project.masks &&
            (props.projectState.project.masks[selectedImage.id]?.path ?? null)
          }
          suggestOverlayUrl={suggestOverlayUrl}
          showSuggestion={showSuggestion}
          cpExcludeFromMaskRed={!!cpAssist?.exclude_from_mask_red}
          cpMaskRedThreshold={cpAssist?.mask_red_threshold ?? 128}
          cpExclusionRects={(cpAssist?.exclusion_rects ?? {})[selectedImage.id] ?? []}
          onUpdateState={props.onApplyState}
          onError={props.onError}
        />
      ) : (
        <div className="pe-disclosure">{tr("No image selected")}</div>
      )}
    </div>
  );
}
