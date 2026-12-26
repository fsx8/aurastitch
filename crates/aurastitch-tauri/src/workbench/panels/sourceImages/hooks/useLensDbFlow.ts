import type { I18nVars } from "../../../../i18n";
import { appInvoke } from "../../../../app/runtime";
import React from "react";
import type { DialogApi } from "../../../../components/dialogs/useDialogs";
import { errorMessage } from "../../../../lib/errors";
import type {
  LensDbAutoMatchResponse,
  LensDbProjectDecisionV1,
  LensDbResolvedMatchV1,
  LensDbSavePreviewResponse,
  LensDbSaveTargetV1,
  LensDbWriteResponse,
  ProjectImageV1,
  ProjectStateResponse,
} from "../../../../app/types";
import type {
  LensDbSaveAudit,
  LensDbSaveContext,
  LensDbSaveDraft,
  LensDbSavePreviewInput,
} from "../LensDbSaveModal";

export function useLensDbFlow(args: {
  tr: (key: string, vars?: I18nVars) => string;
  dialogs: DialogApi;
  selectedLensGroupId: string | null;
  singleImage: ProjectImageV1 | null;
  lensDbDecision: LensDbProjectDecisionV1 | null;
  onError: (msg: string | null) => void;
  onUpdateState: (state: ProjectStateResponse) => void;
}) {
  const [lensDbReview, setLensDbReview] = React.useState<null | {
    resp: LensDbAutoMatchResponse;
    selected_idx: number;
  }>(null);
  const [lensDbSaveOpen, setLensDbSaveOpen] = React.useState(false);
  const [lensDbSaveDraft, setLensDbSaveDraft] = React.useState<LensDbSaveDraft | null>(null);
  const [lensDbSaveContext, setLensDbSaveContext] =
    React.useState<LensDbSaveContext | null>(null);
  const [lensDbSavePreview, setLensDbSavePreview] =
    React.useState<LensDbSavePreviewResponse | null>(null);
  const [lensDbSaveBusy, setLensDbSaveBusy] = React.useState(false);
  const [lensDbSaveError, setLensDbSaveError] = React.useState<string | null>(null);
  const [lensDbSaveAudit, setLensDbSaveAudit] = React.useState<LensDbSaveAudit | null>(null);

  async function autoMatchLensDb() {
    if (!args.selectedLensGroupId) return;
    try {
      args.onError(null);
      const resp = await appInvoke<LensDbAutoMatchResponse>("project_lens_db_auto_match", {
        lens_group_id: args.selectedLensGroupId,
      });
      setLensDbReview({ resp, selected_idx: 0 });
    } catch (error) {
      args.onError(errorMessage(error));
    }
  }

  async function clearLensDbDecision() {
    if (!args.selectedLensGroupId) return;
    const state = await appInvoke<ProjectStateResponse>("project_lens_db_clear_decision", {
      lens_group_id: args.selectedLensGroupId,
    });
    args.onUpdateState(state);
  }

  async function saveLensGroupToLensDb() {
    if (!args.selectedLensGroupId || !args.singleImage?.exif) return;
    const matchedDecision = args.lensDbDecision?.status === "matched" ? args.lensDbDecision : null;
    const defaultEntryId =
      matchedDecision?.candidate.entry_stable_id ??
      args.selectedLensGroupId.replace(/[^a-zA-Z0-9_-]+/g, "-");
    const defaultVariantId = matchedDecision?.candidate.variant_stable_id ?? "default";
    const defaultDisplay = `${args.singleImage.exif.make_name ?? "Unknown"} ${
      args.singleImage.exif.model_name ?? "Camera"
    } / ${args.singleImage.exif.lens_model ?? args.selectedLensGroupId}`;

    setLensDbSaveContext({
      lens_group_id: args.selectedLensGroupId,
      camera_make: args.singleImage.exif.make_name ?? null,
      camera_model: args.singleImage.exif.model_name ?? "Unknown Camera",
      lens_model: args.singleImage.exif.lens_model ?? args.selectedLensGroupId,
      default_display: defaultDisplay,
      matched_entry_id: matchedDecision?.candidate.entry_stable_id ?? null,
      matched_variant_id: matchedDecision?.candidate.variant_stable_id ?? null,
    });
    setLensDbSaveDraft({
      entryId: defaultEntryId,
      variantId: defaultVariantId,
      displayName: defaultDisplay,
      focalRaw: args.singleImage.exif.focal_length_mm
        ? String(args.singleImage.exif.focal_length_mm)
        : "",
      orientationRaw: args.singleImage.exif.orientation
        ? String(args.singleImage.exif.orientation)
        : "",
      confidenceRaw: "",
      recommendation: "pass",
    });
    setLensDbSavePreview(null);
    setLensDbSaveError(null);
    setLensDbSaveAudit(null);
    setLensDbSaveOpen(true);
  }

  async function persistLensDbNoMatch() {
    if (!lensDbReview || !args.selectedLensGroupId) return;
    const ok = await args.dialogs.confirm({
      title: args.tr("Persist decision"),
      message: args.tr(
        "Persist a no-match decision for this lens group? This prevents auto-match from re-prompting on reopen."
      ),
      danger: false,
      confirmText: args.tr("Persist"),
      cancelText: args.tr("Cancel"),
      defaultAction: "confirm",
    });
    if (!ok) return;

    try {
      const state = await appInvoke<ProjectStateResponse>("project_lens_db_record_outcome", {
        lens_group_id: args.selectedLensGroupId,
        outcome: lensDbReview.resp.outcome,
      });
      args.onUpdateState(state);
      setLensDbReview(null);
    } catch (error) {
      args.onError(errorMessage(error));
    }
  }

  async function applyLensDbMatch() {
    if (!lensDbReview || !args.selectedLensGroupId) return;

    try {
      const outcome = lensDbReview.resp.outcome;
      let resolved: LensDbResolvedMatchV1;
      if (outcome.status === "matched") {
        resolved = {
          candidate: outcome.candidate,
          alternatives: outcome.alternatives,
        };
      } else if (outcome.status === "ambiguous") {
        const index = Math.max(
          0,
          Math.min(outcome.candidates.length - 1, lensDbReview.selected_idx)
        );
        resolved = {
          candidate: outcome.candidates[index],
          alternatives: outcome.candidates.filter((_candidate, i) => i !== index),
        };
      } else {
        return;
      }

      const ok = await args.dialogs.confirm({
        title: args.tr("Apply lens DB match"),
        message: args.tr("Apply the selected lens DB match to lens group {id}?", {
          id: args.selectedLensGroupId,
        }),
        confirmText: args.tr("Apply"),
        cancelText: args.tr("Cancel"),
        defaultAction: "confirm",
      });
      if (!ok) return;

      const state = await appInvoke<ProjectStateResponse>("project_lens_db_apply_resolved_match", {
        lens_group_id: args.selectedLensGroupId,
        resolved,
      });
      args.onUpdateState(state);
      setLensDbReview(null);
    } catch (error) {
      args.onError(errorMessage(error));
    }
  }

  async function previewLensDbSave(input: LensDbSavePreviewInput) {
    const context = lensDbSaveContext;
    if (!context) return;

    setLensDbSaveBusy(true);
    setLensDbSaveError(null);
    setLensDbSavePreview(null);

    try {
      let target: LensDbSaveTargetV1;
      if (
        context.matched_entry_id === input.entryId &&
        context.matched_variant_id === input.variantId
      ) {
        target = {
          mode: "replace_variant",
          entry_stable_id: input.entryId,
          variant_stable_id: input.variantId,
        };
      } else if (context.matched_entry_id === input.entryId) {
        target = {
          mode: "create_variant",
          entry_stable_id: input.entryId,
          variant_stable_id: input.variantId,
        };
      } else {
        target = {
          mode: "create_entry",
          entry_stable_id: input.entryId,
          display_name: input.displayName,
          camera_make: context.camera_make,
          camera_model: context.camera_model,
          lens_model: context.lens_model,
          lens_aliases: [],
          variant_stable_id: input.variantId,
        };
      }

      const response = await appInvoke<LensDbSavePreviewResponse>("project_lens_db_prepare_save", {
        lens_group_id: context.lens_group_id,
        target,
        variant_key: {
          focal_length_mm: input.focal,
          focal_length_tolerance_mm: 0.75,
          orientation: input.orientation,
          focus_distance_m: null,
          focus_distance_tolerance_m: 0.25,
        },
        quality: {
          sample_count: 0,
          mean_reprojection_error_px: null,
          confidence_score: input.confidence,
          recommendation: input.recommendation,
        },
      });
      setLensDbSavePreview(response);
    } catch (error) {
      setLensDbSaveError(errorMessage(error));
    } finally {
      setLensDbSaveBusy(false);
    }
  }

  async function commitLensDbSave() {
    const preview = lensDbSavePreview?.preview;
    if (!preview) return;

    const ok = await args.dialogs.confirm({
      title: args.tr("Commit lens DB save"),
      message: args.tr(
        "Write these changes to the global lens DB? A backup will be created when needed."
      ),
      confirmText: args.tr("Commit"),
      cancelText: args.tr("Cancel"),
      defaultAction: "confirm",
    });
    if (!ok) return;

    setLensDbSaveBusy(true);
    setLensDbSaveError(null);
    try {
      const response = await appInvoke<LensDbWriteResponse>("project_lens_db_commit_save", {
        preview,
      });
      setLensDbSaveAudit({ preview, response });
      setLensDbSaveOpen(false);
      setLensDbSavePreview(null);
    } catch (error) {
      setLensDbSaveError(errorMessage(error));
    } finally {
      setLensDbSaveBusy(false);
    }
  }

  return {
    lensDbReview,
    setLensDbReview,
    lensDbSaveOpen,
    setLensDbSaveOpen,
    lensDbSaveDraft,
    setLensDbSaveDraft,
    lensDbSaveContext,
    lensDbSavePreview,
    lensDbSaveBusy,
    lensDbSaveError,
    setLensDbSaveError,
    lensDbSaveAudit,
    autoMatchLensDb,
    clearLensDbDecision,
    saveLensGroupToLensDb,
    persistLensDbNoMatch,
    applyLensDbMatch,
    previewLensDbSave,
    commitLensDbSave,
    closeLensDbSave() {
      setLensDbSaveOpen(false);
      setLensDbSavePreview(null);
      setLensDbSaveError(null);
    },
  };
}
