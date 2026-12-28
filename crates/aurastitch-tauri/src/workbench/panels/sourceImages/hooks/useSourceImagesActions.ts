import React from "react";
import { appInvoke } from "../../../../app/runtime";
import type {
  CameraMetadataOverrideV1,
  MetadataPlacementModeV1,
  ProjectImageV1,
  ProjectStateResponse,
} from "../../../../app/types";
import type { DialogApi } from "../../../../components/dialogs/useDialogs";
import type { I18nVars } from "../../../../i18n";
import { sameOverride } from "../metadataHelpers";

type CameraOverrideDialogState =
  | null
  | { target: "image"; image_ids: number[]; initial: CameraMetadataOverrideV1 | null }
  | { target: "lens_group"; lens_group_id: string; initial: CameraMetadataOverrideV1 | null };

export function useSourceImagesActions(args: {
  tr: (key: string, vars?: I18nVars) => string;
  dialogs: DialogApi;
  images: ProjectImageV1[];
  selectedImageIds: Set<number>;
  selectedImages: ProjectImageV1[];
  selectedLensGroupId: string | null;
  lensGroupOverride: CameraMetadataOverrideV1 | null;
  onError: (msg: string | null) => void;
  onUpdateState: (state: ProjectStateResponse) => void;
}) {
  const [cameraOverrideDialog, setCameraOverrideDialog] =
    React.useState<CameraOverrideDialogState>(null);

  const selectedImageIdsList = React.useMemo(
    () => Array.from(args.selectedImageIds).sort((a, b) => a - b),
    [args.selectedImageIds],
  );

  async function requestSingleField(opts: {
    title: string;
    label: string;
    description?: string | null;
    initialValue?: string;
    placeholder?: string;
    confirmText?: string;
    type?: "text" | "number" | "textarea";
    validate?: (value: string) => string | null;
  }) {
    const values = await args.dialogs.form({
      title: opts.title,
      description: opts.description,
      confirmText: opts.confirmText,
      fields: [
        {
          id: "value",
          label: opts.label,
          type: opts.type ?? "text",
          initialValue: opts.initialValue ?? "",
          placeholder: opts.placeholder,
          validate: opts.validate ? (value) => opts.validate?.(value) ?? null : undefined,
        },
      ],
    });
    return values ? (values.value ?? "") : null;
  }

  async function linkExposure() {
    const gid = await requestSingleField({
      title: args.tr("Link exposure"),
      label: args.tr("Exposure group id"),
      description: args.tr("All selected images will share exposure adjustments."),
      placeholder: "group1",
      validate: (value) => (!value.trim() ? args.tr("Group id is required") : null),
      confirmText: args.tr("Link"),
    });
    if (gid === null) return;
    const state = await appInvoke<ProjectStateResponse>("project_set_image_groups", {
      image_ids: Array.from(args.selectedImageIds),
      exposure_group: gid.trim(),
      wb_group: null,
    });
    args.onUpdateState(state);
  }

  async function unlinkExposure() {
    const state = await appInvoke<ProjectStateResponse>("project_set_image_groups", {
      image_ids: Array.from(args.selectedImageIds),
      exposure_group: "",
      wb_group: null,
    });
    args.onUpdateState(state);
  }

  async function linkWb() {
    const gid = await requestSingleField({
      title: args.tr("Link white balance"),
      label: args.tr("White balance group id"),
      description: args.tr("All selected images will share white balance adjustments."),
      placeholder: "group1",
      validate: (value) => (!value.trim() ? args.tr("Group id is required") : null),
      confirmText: args.tr("Link"),
    });
    if (gid === null) return;
    const state = await appInvoke<ProjectStateResponse>("project_set_image_groups", {
      image_ids: Array.from(args.selectedImageIds),
      exposure_group: null,
      wb_group: gid.trim(),
    });
    args.onUpdateState(state);
  }

  async function unlinkWb() {
    const state = await appInvoke<ProjectStateResponse>("project_set_image_groups", {
      image_ids: Array.from(args.selectedImageIds),
      exposure_group: null,
      wb_group: "",
    });
    args.onUpdateState(state);
  }

  async function setWbOffsets() {
    const values = await args.dialogs.form({
      title: args.tr("Set WB offset"),
      description: args.tr("Apply typed white balance offsets to the current selection."),
      confirmText: args.tr("Apply"),
      fields: [
        {
          id: "kelvin",
          label: args.tr("Kelvin offset"),
          type: "number",
          initialValue: "250",
          description: args.tr("Positive cools, negative warms."),
          validate: (value) => {
            const next = Number(value);
            return Number.isFinite(next) ? null : args.tr("Enter a number");
          },
        },
        {
          id: "tint",
          label: args.tr("Tint offset"),
          type: "number",
          initialValue: "-0.05",
          description: args.tr("Small values (for example -0.05 to 0.05) are typical."),
          validate: (value) => {
            const next = Number(value);
            return Number.isFinite(next) ? null : args.tr("Enter a number");
          },
        },
      ],
    });
    if (!values) return;
    const kelvinOffset = Number(values.kelvin);
    const tintOffset = Number(values.tint);
    const state = await appInvoke<ProjectStateResponse>("project_set_image_wb_offsets", {
      image_ids: Array.from(args.selectedImageIds),
      kelvin_offset: Math.trunc(kelvinOffset),
      tint_offset: tintOffset,
    });
    args.onUpdateState(state);
  }

  async function resetWbOffsets() {
    const state = await appInvoke<ProjectStateResponse>("project_set_image_wb_offsets", {
      image_ids: Array.from(args.selectedImageIds),
      kelvin_offset: 0,
      tint_offset: 0,
    });
    args.onUpdateState(state);
  }

  async function toggleViewpoint() {
    const ids = Array.from(args.selectedImageIds);
    if (ids.length === 0) return;
    const first = args.images.find((image) => image.id === ids[0])?.viewpoint_correction ?? false;
    // Single batched call: one round trip, one undo entry for the selection.
    const state = await appInvoke<ProjectStateResponse>("project_set_images_viewpoint_correction", {
      image_ids: ids,
      enabled: !first,
    });
    args.onUpdateState(state);
  }

  async function setImageCameraOverride() {
    if (selectedImageIdsList.length === 0) return;
    setCameraOverrideDialog({
      target: "image",
      image_ids: selectedImageIdsList,
      initial: sameOverride(
        args.selectedImages.map((image) => image.camera_metadata_override ?? null),
      ),
    });
  }

  async function clearImageCameraOverride() {
    if (selectedImageIdsList.length === 0) return;
    const state = await appInvoke<ProjectStateResponse>("project_set_image_camera_override", {
      image_ids: selectedImageIdsList,
      override_value: null,
    });
    args.onUpdateState(state);
  }

  async function setLensGroupCameraOverride() {
    if (!args.selectedLensGroupId) return;
    setCameraOverrideDialog({
      target: "lens_group",
      lens_group_id: args.selectedLensGroupId,
      initial: args.lensGroupOverride ?? null,
    });
  }

  async function clearLensGroupCameraOverride() {
    if (!args.selectedLensGroupId) return;
    const state = await appInvoke<ProjectStateResponse>("project_set_lens_group_camera_override", {
      lens_group_id: args.selectedLensGroupId,
      override_value: null,
    });
    args.onUpdateState(state);
  }

  async function reapplyCameraMetadata() {
    const ids = args.selectedImageIds.size > 0 ? Array.from(args.selectedImageIds) : null;
    const state = await appInvoke<ProjectStateResponse>("project_reapply_camera_metadata", {
      image_ids: ids,
    });
    args.onUpdateState(state);
  }

  async function setProjectMetadataPlacementEnabled(enabled: boolean) {
    const state = await appInvoke<ProjectStateResponse>(
      "project_set_metadata_placement_project_enabled",
      { enabled },
    );
    args.onUpdateState(state);
  }

  async function setAlreadyPositionedMode(mode: MetadataPlacementModeV1) {
    const state = await appInvoke<ProjectStateResponse>(
      "project_set_metadata_placement_already_positioned_mode",
      { mode },
    );
    args.onUpdateState(state);
  }

  async function setImageMetadataPlacementEnabled(enabled: boolean) {
    if (selectedImageIdsList.length === 0) return;
    const state = await appInvoke<ProjectStateResponse>(
      "project_set_metadata_placement_image_enabled",
      {
        image_ids: selectedImageIdsList,
        enabled,
      },
    );
    args.onUpdateState(state);
  }

  async function forceMetadataReoptimize() {
    try {
      await appInvoke("job_start_align", { dual_fisheye: false, fisheye_model: null });
    } catch (error) {
      args.onError(String(error));
    }
  }

  async function setViewpointCorrection(imageId: number, enabled: boolean) {
    const state = await appInvoke<ProjectStateResponse>("project_set_image_viewpoint_correction", {
      image_id: imageId,
      enabled,
    });
    args.onUpdateState(state);
  }

  // Surface backend failures through the tab's error channel; the actions are
  // fire-and-forget at the call sites (`void action()`), so an unguarded
  // rejection would vanish silently.
  function guarded<A extends unknown[]>(fn: (...a: A) => Promise<void>) {
    return async (...a: A): Promise<void> => {
      try {
        await fn(...a);
      } catch (error) {
        args.onError(String(error));
      }
    };
  }

  return {
    cameraOverrideDialog,
    setCameraOverrideDialog,
    requestSingleField,
    linkExposure: guarded(linkExposure),
    unlinkExposure: guarded(unlinkExposure),
    linkWb: guarded(linkWb),
    unlinkWb: guarded(unlinkWb),
    setWbOffsets: guarded(setWbOffsets),
    resetWbOffsets: guarded(resetWbOffsets),
    toggleViewpoint: guarded(toggleViewpoint),
    setImageCameraOverride: guarded(setImageCameraOverride),
    clearImageCameraOverride: guarded(clearImageCameraOverride),
    setLensGroupCameraOverride: guarded(setLensGroupCameraOverride),
    clearLensGroupCameraOverride: guarded(clearLensGroupCameraOverride),
    reapplyCameraMetadata: guarded(reapplyCameraMetadata),
    setProjectMetadataPlacementEnabled: guarded(setProjectMetadataPlacementEnabled),
    setAlreadyPositionedMode: guarded(setAlreadyPositionedMode),
    setImageMetadataPlacementEnabled: guarded(setImageMetadataPlacementEnabled),
    forceMetadataReoptimize: guarded(forceMetadataReoptimize),
    setViewpointCorrection: guarded(setViewpointCorrection),
  };
}
