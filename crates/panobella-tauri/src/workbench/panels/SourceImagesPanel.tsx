import React from "react";
import { selectUiMode } from "../../app/selectors";
import { useAppStore } from "../../app/store";
import type {
  PanobellaProjectV1,
  CameraMetadataOverrideV1,
  MetadataPlacementModeV1,
  ProjectImageV1,
  ProjectStateResponse,
} from "../../app/types";
import type { CommandActions } from "../../commands/types";
import { CameraOverrideDialog } from "../../components/dialogs/CameraOverrideDialog";
import { useDialogs } from "../../components/dialogs/useDialogs";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { collectHiddenAdvancedIndicators } from "../../uiMode";
import { PtButton } from "../widgets/PtButton";
import { PtDisclosure } from "../widgets/PtDisclosure";
import { fileNameOf, PtPreviewThumb } from "./PtPreviewThumb";
import { useLensDbFlow } from "./sourceImages/hooks/useLensDbFlow";
import { useMetadataFilters } from "./sourceImages/hooks/useMetadataFilters";
import { useSourceImagesActions } from "./sourceImages/hooks/useSourceImagesActions";
import { LensDbReviewModal } from "./sourceImages/LensDbReviewModal";
import { LensDbSaveModal, LensDbSaveAuditNotice } from "./sourceImages/LensDbSaveModal";
import { MetadataExplainModal } from "./sourceImages/MetadataExplainModal";
import {
  fmtMetaNumber,
  metadataDisplayValue,
  metadataRawValue,
  metadataSourceLabel,
  overridePromptValue,
  placementSourceLabel,
} from "./sourceImages/metadataHelpers";
import { SourceImagesFiltersBar } from "./sourceImages/SourceImagesFiltersBar";
import { SourceImagesSelectionPanel } from "./sourceImages/SourceImagesSelectionPanel";
import { SourceImagesToolbar } from "./sourceImages/SourceImagesToolbar";

/**
 * Source Images panel: the tall-row table
 * `# | Image (thumb) | File Name (truncated path) | Width | Height`, no
 * zebra. Click selects (the shell's selection drives the Images menu);
 * right-click opens the table context menu with the select/include/remove
 * commands (§3.1: the old FiltersBar/SelectionPanel tools moved there).
 *
 * The bottom "Panobella extras" section hosts the Panobella-specific bulk
 * tools whose home is this context (§3.1: metadata filters/overrides, camera
 * overrides, placement controls, the per-group lens-DB flow) — components
 * and IPC reused unchanged from the retired SourceImagesTab.
 */

/** Middle-truncation for the File Name column. */
export function truncateMiddlePath(path: string, max = 48): string {
  if (path.length <= max) return path;
  const nameLength = fileNameOf(path).length;
  const headKeep = Math.max(8, max - nameLength - 4);
  const head = path.slice(0, headKeep);
  const tail = path.slice(Math.max(head.length, path.length - (nameLength + 1)));
  return `${head} … ${tail.startsWith("/") ? tail : `/${tail}`}`;
}

/**
 * Per-image source dimensions through the `image_dimensions` seam, rendered
 * into the Width/Height columns.
 */
function useSourceDimensions(images: ProjectImageV1[]): Dims {
  const [dims, setDims] = React.useState<Dims>({});
  const cacheRef = React.useRef<Map<string, string>>(new Map());
  const key = images
    .map((image) => `${image.id}:${image.image.path}`)
    .sort()
    .join("|");
  React.useEffect(() => {
    let canceled = false;
    const pending = images.filter((image) => {
      const cacheKey = `${image.id}:${image.image.path}`;
      return !cacheRef.current.has(cacheKey) && dims[image.id] === undefined;
    });
    if (pending.length === 0) return;
    void (async () => {
      for (let i = 0; i < pending.length; i += 10) {
        const batch = pending.slice(i, i + 10);
        const resolved = await Promise.all(
          batch.map(async (image) => {
            const cacheKey = `${image.id}:${image.image.path}`;
            try {
              const result = await appInvoke<{ width: number; height: number }>(
                "image_dimensions",
                {
                  path: image.image.path,
                },
              );
              return { id: image.id, cacheKey, label: `${result.width}×${result.height}` };
            } catch {
              return { id: image.id, cacheKey, label: "" };
            }
          }),
        );
        if (canceled) return;
        setDims((prev) => {
          let next = prev;
          for (const item of resolved) {
            cacheRef.current.set(item.cacheKey, item.label);
            if (!item.label || prev[item.id] !== undefined) continue;
            if (next === prev) next = { ...prev };
            next[item.id] = item.label;
          }
          return next;
        });
      }
    })();
    return () => {
      canceled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  return dims;
}

type Dims = Record<number, string>;

type ContextMenuState = { x: number; y: number } | null;

export function SourceImagesPanel(props: { commandActions?: CommandActions }) {
  const tr = useTr();
  const dialogs = useDialogs();
  const projectState = useAppStore((store) => store.projectState);
  const sourceImagesView = useAppStore((store) => store.sourceImagesView);
  const warpStateKey = `${projectState?.project?.camera_solution ? "solved" : "unsolved"}:${projectState?.solution_stale ? "stale" : "fresh"}`;
  const selectedImageIds = useAppStore((store) => store.selectedImageIds);
  const setSelectedImageIds = useAppStore((store) => store.setSelectedImageIds);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const uiMode = useAppStore(selectUiMode);
  const [contextMenu, setContextMenu] = React.useState<ContextMenuState>(null);
  const [extrasOpen, setExtrasOpen] = React.useState(false);
  const [explainImageId, setExplainImageId] = React.useState<number | null>(null);

  const project = projectState?.project as PanobellaProjectV1 | null;
  const images = React.useMemo(() => project?.images ?? [], [project]);
  const dims = useSourceDimensions(images);
  const selectedRef = React.useRef(selectedImageIds);
  React.useEffect(() => {
    selectedRef.current = selectedImageIds;
  }, [selectedImageIds]);

  // ---- Panobella extras state (mirrors the retired SourceImagesTab) ----
  const lensGroupOverrides = project?.lens_group_camera_overrides ?? {};
  const metadataPlacement = project?.metadata_placement ?? {
    enabled: true,
    already_positioned_mode: "auto" as MetadataPlacementModeV1,
    detected_already_positioned: false,
    detection_reason: null,
    images: {},
  };
  const selectedImages = React.useMemo(
    () => images.filter((img) => selectedImageIds.has(img.id)),
    [images, selectedImageIds],
  );
  const singleSelected = selectedImageIds.size === 1 ? Array.from(selectedImageIds)[0] : null;
  const singleImage =
    singleSelected !== null ? (images.find((img) => img.id === singleSelected) ?? null) : null;
  const selectedLensGroupId = singleImage?.lens_group_id ?? null;
  const lensGroupOverride = selectedLensGroupId
    ? (lensGroupOverrides[selectedLensGroupId] ?? null)
    : null;
  const lensDbDecision = selectedLensGroupId
    ? (project?.lens_db_decisions?.[selectedLensGroupId] ?? null)
    : null;
  const anySelectedImageOverride = selectedImages.some((image) => !!image.camera_metadata_override);
  const singlePlacement = singleImage
    ? (metadataPlacement.images[String(singleImage.id)] ?? null)
    : null;
  const selectedPlacementEntries = selectedImages.map(
    (image) => metadataPlacement.images[String(image.id)] ?? null,
  );
  const selectedPlacementAllDisabled =
    selectedPlacementEntries.length > 0 &&
    selectedPlacementEntries.every((entry) => entry?.enabled === false);
  const {
    metaFilterText,
    setMetaFilterText,
    metaFilterMissing,
    setMetaFilterMissing,
    metaFilterOverrides,
    setMetaFilterOverrides,
    metaFilterDbMatched,
    setMetaFilterDbMatched,
    displayedImages,
  } = useMetadataFilters(
    images,
    lensGroupOverrides as Record<string, CameraMetadataOverrideV1 | null>,
  );
  const {
    cameraOverrideDialog,
    setCameraOverrideDialog,
    linkExposure,
    unlinkExposure,
    linkWb,
    unlinkWb,
    setWbOffsets,
    resetWbOffsets,
    toggleViewpoint,
    setImageCameraOverride,
    clearImageCameraOverride,
    setLensGroupCameraOverride,
    clearLensGroupCameraOverride,
    reapplyCameraMetadata,
    setProjectMetadataPlacementEnabled,
    setAlreadyPositionedMode,
    setImageMetadataPlacementEnabled,
    forceMetadataReoptimize,
  } = useSourceImagesActions({
    tr,
    dialogs,
    images,
    selectedImageIds,
    selectedImages,
    selectedLensGroupId,
    lensGroupOverride,
    onError: setError,
    onUpdateState: applyProjectState,
  });
  const lensDbFlow = useLensDbFlow({
    tr,
    dialogs,
    selectedLensGroupId,
    singleImage,
    lensDbDecision,
    onError: setError,
    onUpdateState: applyProjectState,
  });

  React.useEffect(() => {
    if (!contextMenu) return;
    const close = () => setContextMenu(null);
    window.addEventListener("click", close);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("resize", close);
    };
  }, [contextMenu]);

  if (!projectState || images.length === 0) {
    return <div className="pt-panel-empty">{tr("No images: add source images first.")}</div>;
  }

  const selectRow = (id: number, additive: boolean) => {
    const next = new Set(additive ? selectedRef.current : []);
    if (additive && next.has(id)) {
      next.delete(id);
    } else {
      next.add(id);
    }
    setSelectedImageIds(next);
  };

  const runContext = (action: (actions: CommandActions) => void | Promise<void>) => {
    const actions = props.commandActions;
    if (!actions) return;
    setContextMenu(null);
    void action(actions);
  };

  const contextEntries: Array<
    | {
        label: string;
        run: (actions: CommandActions) => void | Promise<void>;
        enabled?: boolean;
      }
    | "separator"
  > = [
    { label: tr("Select All Images"), run: (a) => a.images_select("all") },
    {
      label: tr("Select No Images"),
      run: (a) => a.images_select("none"),
      enabled: selectedImageIds.size > 0,
    },
    "separator",
    {
      label: tr("Include In Panorama"),
      run: (a) => a.images_set_selected_included(true),
      enabled: selectedImageIds.size > 0,
    },
    {
      label: tr("Exclude From Panorama"),
      run: (a) => a.images_set_selected_included(false),
      enabled: selectedImageIds.size > 0,
    },
    "separator",
    {
      label: tr("Move Up"),
      run: (a) => a.images_move_selected(-1),
      enabled: selectedImageIds.size === 1,
    },
    {
      label: tr("Move Down"),
      run: (a) => a.images_move_selected(1),
      enabled: selectedImageIds.size === 1,
    },
    "separator",
    {
      label: tr("Open Containing Folder"),
      run: (a) => a.images_open_containing_folder(),
      enabled: selectedImageIds.size === 1,
    },
    {
      label: tr("Remove Selected Images"),
      run: (a) => a.images_remove_selected(),
      enabled: selectedImageIds.size > 0,
    },
  ];

  const moveSelected = async (delta: -1 | 1) => {
    if (selectedImageIds.size !== 1) return;
    const [id] = Array.from(selectedImageIds);
    const idx = images.findIndex((img) => img.id === id);
    const j = idx + delta;
    if (idx < 0 || j < 0 || j >= images.length) return;
    const order = images.map((img) => img.id);
    const tmp = order[idx];
    order[idx] = order[j];
    order[j] = tmp;
    const nextState = await appInvoke<ProjectStateResponse>("project_reorder_images", {
      new_order: order,
    });
    applyProjectState(nextState);
  };

  // Simple mode keeps the table but hides the advanced Panobella
  // tools behind the indicator (E7 owns the full Simple mode layout).
  const hiddenIndicators = collectHiddenAdvancedIndicators(project);
  const alignmentHidden = uiMode === "simple" && hiddenIndicators.some((i) => i.id === "alignment");

  return (
    <div className="pt-source-images" data-testid="source-images-panel">
      {alignmentHidden ? (
        <div className="as-status-note as-status-warning">
          <div className="text-xs font-extrabold">
            {tr("Hidden advanced alignment settings are active.")}
          </div>
          <div className="mt-1 text-xs">
            {tr(
              "Switch to Advanced mode to edit rig, stereo, metadata placement, viewpoint, and grouping overrides.",
            )}
          </div>
        </div>
      ) : null}
      <div className="pt-source-images-scroll">
        {sourceImagesView === "thumbnails" ? (
          // Thumbnail mode: large tiles + file-name captions; the
          // same selection/reorder context menu applies per tile.
          <div className="pt-si-thumbgrid" role="listbox" aria-multiselectable="true">
            {displayedImages.map((image) => {
              const selected = selectedImageIds.has(image.id);
              return (
                <div
                  key={image.id}
                  role="option"
                  aria-selected={selected}
                  className={selected ? "pt-si-tile pt-si-tile-selected" : "pt-si-tile"}
                  data-image-id={image.id}
                  onClick={(event) => selectRow(image.id, event.metaKey || event.ctrlKey)}
                  onContextMenu={(event) => {
                    event.preventDefault();
                    if (!selected) selectRow(image.id, false);
                    setContextMenu({ x: event.clientX, y: event.clientY });
                  }}
                >
                  <PtPreviewThumb
                    imageId={image.id}
                    path={image.image.path}
                    maxDimension={256}
                    alt={fileNameOf(image.image.path)}
                    warped
                    warpStateKey={warpStateKey}
                  />
                  <div className="pt-si-tile-caption" title={image.image.path}>
                    {truncateMiddlePath(image.image.path)}
                  </div>
                </div>
              );
            })}
          </div>
        ) : (
          <table className="pt-source-images-table">
            <thead>
              <tr>
                <th className="pt-si-num" aria-label="#" />
                <th className="pt-si-thumb">{tr("Image")}</th>
                <th>{tr("File Name")}</th>
                <th className="pt-si-dim">{tr("Width")}</th>
                <th className="pt-si-dim">{tr("Height")}</th>
              </tr>
            </thead>
            <tbody>
              {displayedImages.map((image) => {
                const index = images.findIndex((img) => img.id === image.id);
                const selected = selectedImageIds.has(image.id);
                return (
                  <tr
                    key={image.id}
                    className={selected ? "pt-si-row pt-si-row-selected" : "pt-si-row"}
                    data-image-id={image.id}
                    onClick={(event) => selectRow(image.id, event.metaKey || event.ctrlKey)}
                    onContextMenu={(event) => {
                      event.preventDefault();
                      if (!selected) selectRow(image.id, false);
                      setContextMenu({ x: event.clientX, y: event.clientY });
                    }}
                  >
                    <td className="pt-si-num">{index + 1}</td>
                    <td className="pt-si-thumb">
                      <PtPreviewThumb
                        imageId={image.id}
                        path={image.image.path}
                        maxDimension={96}
                        alt={fileNameOf(image.image.path)}
                        warped
                        warpStateKey={warpStateKey}
                      />
                    </td>
                    <td className="pt-si-file" title={image.image.path}>
                      {/* Basename in the cell, full path in the
                        tooltip — a mid-path-ellipsized absolute path reads as
                        noise and hides the filename. */}
                      {fileNameOf(image.image.path)}
                    </td>
                    <td className="pt-si-dim">{dims[image.id]?.split("×")[0] ?? ""}</td>
                    <td className="pt-si-dim">{dims[image.id]?.split("×")[1] ?? ""}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {contextMenu ? (
        <div
          className="pt-context-menu"
          role="menu"
          data-testid="source-images-context"
          style={{ left: contextMenu.x, top: contextMenu.y }}
        >
          {contextEntries.map((entry, index) =>
            entry === "separator" ? (
              <div key={`sep-${index}`} className="pt-context-sep" />
            ) : (
              <button
                key={entry.label}
                type="button"
                role="menuitem"
                className={
                  entry.enabled === false
                    ? "pt-context-item pt-context-item-disabled"
                    : "pt-context-item"
                }
                disabled={entry.enabled === false}
                onClick={() => runContext(entry.run)}
              >
                {entry.label}
              </button>
            ),
          )}
        </div>
      ) : null}

      {uiMode !== "simple" ? (
        <PtDisclosure
          className="pt-lens-extras pt-source-extras"
          label={tr("Panobella extras")}
          hint={tr("Metadata filters, bulk tools, and the lens-DB flow for this project")}
          open={extrasOpen}
          onToggle={setExtrasOpen}
          bodyClassName="pt-lens-extras-body as-support-disclosure-body"
        >
          <SourceImagesFiltersBar
            tr={tr}
            total={images.length}
            shown={displayedImages.length}
            text={metaFilterText}
            missing={metaFilterMissing}
            overrides={metaFilterOverrides}
            dbMatched={metaFilterDbMatched}
            onTextChange={setMetaFilterText}
            onMissingChange={setMetaFilterMissing}
            onOverridesChange={setMetaFilterOverrides}
            onDbMatchedChange={setMetaFilterDbMatched}
          />

          <SourceImagesToolbar
            tr={tr}
            simpleMode={false}
            images={images}
            selectedCount={selectedImageIds.size}
            singleImage={singleImage}
            selectedLensGroupId={selectedLensGroupId}
            lensGroupOverrideActive={!!lensGroupOverride}
            lensDbDecisionActive={!!lensDbDecision}
            anySelectedImageOverride={anySelectedImageOverride}
            onRemove={() => {
              void props.commandActions?.images_remove_selected();
            }}
            onMoveUp={() => {
              void moveSelected(-1);
            }}
            onMoveDown={() => {
              void moveSelected(1);
            }}
            onSort={() => {
              void props.commandActions?.images_sort();
            }}
            onOpenFile={() => {
              if (!singleImage) return;
              void appInvoke("open_path", { path: singleImage.image.path }).catch(() => {});
            }}
            onLinkExposure={() => {
              void linkExposure();
            }}
            onUnlinkExposure={() => {
              void unlinkExposure();
            }}
            onLinkWb={() => {
              void linkWb();
            }}
            onUnlinkWb={() => {
              void unlinkWb();
            }}
            onSetWbOffset={() => {
              void setWbOffsets();
            }}
            onResetWbOffset={() => {
              void resetWbOffsets();
            }}
            onToggleViewpoint={() => {
              void toggleViewpoint();
            }}
            onSetImageOverride={() => {
              void setImageCameraOverride();
            }}
            onClearImageOverride={() => {
              void clearImageCameraOverride();
            }}
            onSetLensGroupOverride={() => {
              void setLensGroupCameraOverride();
            }}
            onClearLensGroupOverride={() => {
              void clearLensGroupCameraOverride();
            }}
            onAutoMatchLensDb={() => {
              void lensDbFlow.autoMatchLensDb();
            }}
            onSaveLensGroupToLensDb={() => {
              void lensDbFlow.saveLensGroupToLensDb();
            }}
            onClearLensDbDecision={() => {
              void lensDbFlow.clearLensDbDecision();
            }}
            onReapplyCameraMetadata={() => {
              void reapplyCameraMetadata();
            }}
          />

          {singleImage ? (
            <div className="pt-lens-extras-actions">
              <PtButton
                onClick={() => setExplainImageId(singleImage.id)}
                title={tr("Show the raw metadata values and their sources for this image.")}
              >
                {tr("Explain")}
              </PtButton>
              <span className="pt-lens-decision">
                {tr("Raw metadata provenance for {name}", {
                  name: fileNameOf(singleImage.image.path),
                })}
              </span>
            </div>
          ) : null}

          {selectedImages.length > 0 ? (
            <SourceImagesSelectionPanel
              tr={tr}
              simpleMode={false}
              singleImage={singleImage}
              selectedImages={selectedImages}
              selectedImageCount={selectedImageIds.size}
              selectedLensGroupId={selectedLensGroupId}
              lensGroupOverrideLabel={overridePromptValue(lensGroupOverride)}
              lensDbDecision={lensDbDecision}
              metadataPlacement={metadataPlacement}
              singlePlacement={singlePlacement}
              selectedPlacementAllDisabled={selectedPlacementAllDisabled}
              setProjectMetadataPlacementEnabled={(enabled) => {
                void setProjectMetadataPlacementEnabled(enabled);
              }}
              setImageMetadataPlacementEnabled={(enabled) => {
                void setImageMetadataPlacementEnabled(enabled);
              }}
              setAlreadyPositionedMode={(mode) => {
                void setAlreadyPositionedMode(mode);
              }}
              forceMetadataReoptimize={() => {
                void forceMetadataReoptimize();
              }}
              metadataSourceLabel={metadataSourceLabel}
              placementSourceLabel={placementSourceLabel}
              fmtMetaNumber={fmtMetaNumber}
              overridePromptValue={overridePromptValue}
              lensGroupOverrideActive={!!lensGroupOverride}
            />
          ) : null}
        </PtDisclosure>
      ) : null}

      <CameraOverrideDialog
        open={!!cameraOverrideDialog}
        title={
          cameraOverrideDialog?.target === "lens_group"
            ? tr("Lens group override")
            : cameraOverrideDialog?.image_ids.length && cameraOverrideDialog.image_ids.length > 1
              ? tr("Selected image override")
              : tr("Image override")
        }
        initialValue={cameraOverrideDialog?.initial}
        onCancel={() => setCameraOverrideDialog(null)}
        onApply={async (override_value) => {
          const d = cameraOverrideDialog;
          if (!d) return;
          setError(null);
          try {
            if (d.target === "image") {
              const s = await appInvoke<ProjectStateResponse>("project_set_image_camera_override", {
                image_ids: d.image_ids,
                override_value,
              });
              applyProjectState(s);
            } else {
              const s = await appInvoke<ProjectStateResponse>(
                "project_set_lens_group_camera_override",
                {
                  lens_group_id: d.lens_group_id,
                  override_value,
                },
              );
              applyProjectState(s);
            }
            setCameraOverrideDialog(null);
          } catch (error: unknown) {
            setError(String(error));
          }
        }}
      />

      <MetadataExplainModal
        openImageId={explainImageId}
        images={images}
        lensGroupOverrides={lensGroupOverrides as Record<string, CameraMetadataOverrideV1 | null>}
        tr={tr}
        onClose={() => setExplainImageId(null)}
        metadataDisplayValue={metadataDisplayValue}
        metadataRawValue={metadataRawValue}
        metadataSourceLabel={metadataSourceLabel}
        overridePromptValue={overridePromptValue}
        fmtMetaNumber={fmtMetaNumber}
      />

      <LensDbReviewModal
        review={lensDbFlow.lensDbReview}
        selectedLensGroupId={selectedLensGroupId}
        tr={tr}
        onClose={() => lensDbFlow.setLensDbReview(null)}
        onSelectCandidate={(index) =>
          lensDbFlow.setLensDbReview((prev) => (prev ? { ...prev, selected_idx: index } : prev))
        }
        onPersistNoMatch={() => void lensDbFlow.persistLensDbNoMatch()}
        onApplyMatch={() => void lensDbFlow.applyLensDbMatch()}
      />

      <LensDbSaveModal
        open={lensDbFlow.lensDbSaveOpen}
        draft={lensDbFlow.lensDbSaveDraft}
        context={lensDbFlow.lensDbSaveContext}
        preview={lensDbFlow.lensDbSavePreview}
        busy={lensDbFlow.lensDbSaveBusy}
        error={lensDbFlow.lensDbSaveError}
        tr={tr}
        onClose={() => {
          lensDbFlow.closeLensDbSave();
        }}
        onDraftChange={lensDbFlow.setLensDbSaveDraft}
        onPreview={lensDbFlow.previewLensDbSave}
        onCommit={lensDbFlow.commitLensDbSave}
      />
      <LensDbSaveAuditNotice audit={lensDbFlow.lensDbSaveAudit} tr={tr} />
    </div>
  );
}
