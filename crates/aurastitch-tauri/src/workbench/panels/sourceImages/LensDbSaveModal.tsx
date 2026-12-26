import type { I18nVars } from "../../../i18n";
import React from "react";
import { Modal } from "../../../components/dialogs/Modal";
import { StructuredDiffView } from "../../../components/dialogs/StructuredDiffView";
import type {
  LensDbSavePreviewResponse,
  LensDbSavePreviewV1,
  LensDbWriteResponse,
} from "../../../app/types";

export type LensDbSaveDraft = {
  entryId: string;
  variantId: string;
  displayName: string;
  focalRaw: string;
  orientationRaw: string;
  confidenceRaw: string;
  recommendation: string;
};

export type LensDbSaveContext = {
  lens_group_id: string;
  camera_make: string | null;
  camera_model: string;
  lens_model: string;
  default_display: string;
  matched_entry_id: string | null;
  matched_variant_id: string | null;
};

export type LensDbSaveAudit = {
  preview: LensDbSavePreviewV1;
  response: LensDbWriteResponse;
};

export type LensDbSavePreviewInput = {
  entryId: string;
  variantId: string;
  displayName: string;
  focal: number | null;
  orientation: number | null;
  confidence: number | null;
  recommendation: string | null;
};

export function LensDbSaveModal(props: {
  open: boolean;
  draft: LensDbSaveDraft | null;
  context: LensDbSaveContext | null;
  preview: LensDbSavePreviewResponse | null;
  busy: boolean;
  error: string | null;
  tr: (key: string, vars?: I18nVars) => string;
  onClose: () => void;
  onDraftChange: (next: LensDbSaveDraft) => void;
  onPreview: (input: LensDbSavePreviewInput) => Promise<void>;
  onCommit: () => Promise<void>;
}) {
  const draft = props.draft;
  const context = props.context;
  const entryId = draft?.entryId.trim() ?? "";
  const variantId = draft?.variantId.trim() ?? "";
  const focal = draft?.focalRaw.trim() ? Number(draft.focalRaw) : null;
  const orientation = draft?.orientationRaw.trim() ? Number(draft.orientationRaw) : null;
  const confidence = draft?.confidenceRaw.trim() ? Number(draft.confidenceRaw) : null;
  const numericOk =
    (!draft?.focalRaw.trim() || (focal !== null && Number.isFinite(focal))) &&
    (!draft?.orientationRaw.trim() || (orientation !== null && Number.isFinite(orientation))) &&
    (!draft?.confidenceRaw.trim() || (confidence !== null && Number.isFinite(confidence)));
  const idsOk = !!entryId && !!variantId;
  const canPreview = !!draft && !!context && idsOk && numericOk && !props.busy;

  return (
    <Modal
      open={props.open}
      title={props.tr("Save lens group to lens DB")}
      onClose={props.onClose}
      width="min(920px, 100%)"
      footer={
        <>
          <button onClick={props.onClose} className="text-xs">
            {props.tr("Close")}
          </button>
          <button
            disabled={props.busy || !props.preview}
            onClick={() => void props.onCommit()}
            className="text-xs"
          >
            {props.tr("Commit")}
          </button>
        </>
      }
    >
      {!draft || !context ? (
        <div className="text-xs text-base-content/60">
          {props.tr("No lens group selected.")}
        </div>
      ) : (
        <>
          <div className="text-xs text-base-content/70">
            Lens group: <span className="font-mono">{context.lens_group_id}</span>
          </div>
          <div className="mt-3 grid gap-2.5 md:grid-cols-2">
            <label className="text-xs text-base-content/70">
              Entry id
              <input
                value={draft.entryId}
                onChange={(event) =>
                  props.onDraftChange({ ...draft, entryId: event.target.value })
                }
                className="input input-bordered mt-1.5 w-full font-mono"
              />
            </label>
            <label className="text-xs text-base-content/70">
              Variant id
              <input
                value={draft.variantId}
                onChange={(event) =>
                  props.onDraftChange({ ...draft, variantId: event.target.value })
                }
                className="input input-bordered mt-1.5 w-full font-mono"
              />
            </label>
            <label className="text-xs text-base-content/70 md:col-span-2">
              Display name
              <input
                value={draft.displayName}
                onChange={(event) =>
                  props.onDraftChange({ ...draft, displayName: event.target.value })
                }
                placeholder={context.default_display}
                className="input input-bordered mt-1.5 w-full"
              />
            </label>
            <label className="text-xs text-base-content/70">
              Focal length (mm)
              <input
                value={draft.focalRaw}
                onChange={(event) =>
                  props.onDraftChange({ ...draft, focalRaw: event.target.value })
                }
                placeholder="optional"
                className="input input-bordered mt-1.5 w-full"
              />
            </label>
            <label className="text-xs text-base-content/70">
              Orientation
              <input
                value={draft.orientationRaw}
                onChange={(event) =>
                  props.onDraftChange({ ...draft, orientationRaw: event.target.value })
                }
                placeholder="optional"
                className="input input-bordered mt-1.5 w-full"
              />
            </label>
            <label className="text-xs text-base-content/70">
              Confidence score
              <input
                value={draft.confidenceRaw}
                onChange={(event) =>
                  props.onDraftChange({ ...draft, confidenceRaw: event.target.value })
                }
                placeholder="optional"
                className="input input-bordered mt-1.5 w-full"
              />
            </label>
            <label className="text-xs text-base-content/70">
              Recommendation
              <input
                value={draft.recommendation}
                onChange={(event) =>
                  props.onDraftChange({ ...draft, recommendation: event.target.value })
                }
                placeholder="pass"
                className="input input-bordered mt-1.5 w-full"
              />
            </label>
          </div>

          {!idsOk ? (
            <div className="mt-2.5 text-xs text-error">
              {props.tr("Entry id and variant id are required.")}
            </div>
          ) : null}
          {!numericOk ? (
            <div className="mt-2.5 text-xs text-error">
              {props.tr("Numeric fields must be valid numbers when provided.")}
            </div>
          ) : null}

          <div className="mt-3 flex flex-wrap gap-2">
            <button
              className="btn btn-sm"
              disabled={!canPreview}
              onClick={() =>
                void props.onPreview({
                  entryId,
                  variantId,
                  displayName: (draft.displayName.trim() || context.default_display).trim(),
                  focal,
                  orientation,
                  confidence,
                  recommendation: draft.recommendation.trim()
                    ? draft.recommendation.trim()
                    : null,
                })
              }
            >
              {props.busy ? props.tr("Previewing...") : props.tr("Preview changes")}
            </button>
            {props.preview ? (
              <div className="my-auto text-xs text-base-content/60">
                {props.tr("Diff fields: {n}", {
                  n: props.preview.preview.diffs.length,
                })}{" "}
                ·{" "}
                {props.tr("Matching lens groups: {n}", {
                  n: props.preview.preview.compatibility.matching_lens_group_ids.length,
                })}
              </div>
            ) : null}
          </div>

          {props.error ? (
            <div className="mt-2.5 text-xs text-error">{props.error}</div>
          ) : null}

          {props.preview ? (
            <div className="mt-3.5 border-t border-base-300 pt-3">
              <StructuredDiffView
                title={props.tr("Structured diff")}
                emptyLabel={props.tr("(no changes)")}
                diffs={props.preview.preview.diffs}
              />

              <div className="mt-3.5 text-xs font-extrabold">
                {props.tr("Compatibility")}
              </div>
              <div className="mt-2 text-xs text-base-content/70">
                {props.tr("Projects: {n}", {
                  n: props.preview.preview.compatibility.matching_project_ids.length,
                })}{" "}
                ·{" "}
                {props.tr("Lens groups: {n}", {
                  n: props.preview.preview.compatibility.matching_lens_group_ids.length,
                })}{" "}
                ·{" "}
                {props.tr("Images: {n}", {
                  n: props.preview.preview.compatibility.matching_image_ids.length,
                })}
              </div>
              <div className="mt-2 text-xs text-base-content/70">
                {props.preview.preview.will_create_backup
                  ? props.tr("Backup: {id}", {
                      id: props.preview.preview.backup_id ?? "(generated)",
                    })
                  : props.tr("Backup: none")}
              </div>
              <div className="mt-2 text-[11px] text-base-content/55">
                DB path: <span className="font-mono">{props.preview.global_db_path}</span>
              </div>
            </div>
          ) : null}
        </>
      )}
    </Modal>
  );
}

export function LensDbSaveAuditNotice(props: {
  audit: LensDbSaveAudit | null;
  tr: (key: string, vars?: I18nVars) => string;
}) {
  if (!props.audit) return null;
  return (
    <div className="mt-3 rounded-box border border-success/30 bg-success/10 p-3">
      <div className="text-xs font-extrabold text-success">
        {props.tr("Lens DB save committed")}
      </div>
      <div className="mt-1.5 text-xs text-success/90">
        {props.tr("Target: {entry}/{variant}", {
          entry:
            props.audit.preview.target.mode === "create_entry" ||
            props.audit.preview.target.mode === "create_variant" ||
            props.audit.preview.target.mode === "replace_variant"
              ? props.audit.preview.target.entry_stable_id
              : "",
          variant: props.audit.preview.target.variant_stable_id,
        })}
      </div>
      <div className="mt-1 text-xs text-success">
        {props.tr("Changed fields: {count}", {
          count: props.audit.preview.diffs.length,
        })}{" "}
        ·{" "}
        {props.tr("Matching lens groups: {count}", {
          count: props.audit.preview.compatibility.matching_lens_group_ids.length,
        })}
      </div>
      <div className="mt-1 text-xs text-success">
        {props.audit.preview.backup_id
          ? props.tr("Backup recorded in DB history as {id}", {
              id: props.audit.preview.backup_id,
            })
          : props.tr("No backup was required for this change")}
      </div>
      <div className="mt-1 text-[11px] font-mono text-success/70">
        {props.audit.response.global_db_path}
      </div>
    </div>
  );
}
