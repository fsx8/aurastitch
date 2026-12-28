/** What can be done with the photos selected in the table, in the column. */

import React from "react";
import { useAppStore } from "../../../app/store";
import type {
  CameraMetadataOverrideV1,
  MetadataPlacementModeV1,
  MetadataValueSource,
  ProjectStateResponse,
} from "../../../app/types";
import type { CommandActions } from "../../../commands/types";
import { CameraOverrideDialog } from "../../../components/dialogs/CameraOverrideDialog";
import { useDialogs } from "../../../components/dialogs/useDialogs";
import { k, useI18n, useTr } from "../../../i18n";
import { appInvoke } from "../../../runtime";
import { useLensDbFlow } from "../../panels/sourceImages/hooks/useLensDbFlow";
import { LensDbReviewModal } from "../../panels/sourceImages/LensDbReviewModal";
import { LensDbSaveAuditNotice, LensDbSaveModal } from "../../panels/sourceImages/LensDbSaveModal";
import { MetadataExplainModal } from "../../panels/sourceImages/MetadataExplainModal";
import {
  fmtMetaNumber,
  metadataDisplayValue,
  metadataRawValue,
  metadataSourceLabel,
  overridePromptValue,
  sameOverride,
} from "../../panels/sourceImages/metadataHelpers";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { Checkbox } from "../controls/Checkbox";
import { Segmented } from "../controls/Segmented";
import { mixed } from "./PhotosColumn";
import { newGroupName } from "./photoTable";

const SOURCES: Record<MetadataValueSource, string> = {
  exif: k("from the photo"),
  raw: k("from the photo"),
  xmp: k("from the photo"),
  database: k("from the database"),
  override: k("set by hand"),
  missing: k("missing"),
};

const PLACE_SOURCES: Record<string, string> = {
  drone: k("from the drone"),
  phone_imu: k("from the phone's sensors"),
  pano_xmp: k("from the panorama data"),
  compass: k("from the compass"),
};

/** The camera's own clock; it says no time zone, so none is applied. */
function takenText(time: string | null | undefined, locale: string): string {
  const date = new Date((time ?? "").replace(/(Z|[+-]\d\d:?\d\d)$/, ""));
  if (Number.isNaN(date.getTime())) return time ?? "";
  return date.toLocaleString(locale === "pseudo" ? "en" : locale, {
    dateStyle: "medium",
    timeStyle: "short",
  });
}

type Override = { group: string | null; initial: CameraMetadataOverrideV1 | null };

export function PhotoTools(props: {
  projectState: ProjectStateResponse;
  selected: ReadonlySet<number>;
  commits: EditorCommits;
  commandActions: CommandActions;
  onBeforeInclude: () => void;
  onAlign: () => void;
}) {
  const tr = useTr();
  const { locale } = useI18n();
  const dialogs = useDialogs();
  const setError = useAppStore((state) => state.setError);
  const applyProjectState = useAppStore((state) => state.applyProjectState);
  const { commits, commandActions, selected } = props;
  const { project } = props.projectState;
  const [override, setOverride] = React.useState<Override | null>(null);
  const [explained, setExplained] = React.useState<number | null>(null);

  const photos = project.images.filter((photo) => selected.has(photo.id));
  const ids = photos.map((photo) => photo.id);
  const none = ids.length === 0;
  const one = photos.length === 1 ? photos[0] : null;
  const lensGroup = one?.lens_group_id ?? null;
  const groupOverrides = (project.lens_group_camera_overrides ?? {}) as Record<
    string,
    CameraMetadataOverrideV1 | null
  >;
  const groupOverride = lensGroup ? (groupOverrides[lensGroup] ?? null) : null;
  const decision = lensGroup ? (project.lens_db_decisions?.[lensGroup] ?? null) : null;
  const placement = project.metadata_placement;
  const prior = one ? placement?.images[String(one.id)] : null;

  const run = (command: string, args?: Record<string, unknown>) => void commits.run(command, args);
  const include = (enabled: boolean) => {
    props.onBeforeInclude();
    run("project_set_images_enabled", { image_ids: ids, enabled });
  };
  /** Photos of one group share their exposure or white balance. */
  const share = (field: "exposure_group" | "wb_group", on: boolean) => {
    const used = project.images.map((image) => image[`${field}_id`]);
    const name = on ? newGroupName(used) : "";
    run("project_set_image_groups", {
      image_ids: ids,
      exposure_group: null,
      wb_group: null,
      [field]: name,
    });
  };
  const lensDb = useLensDbFlow({
    tr,
    dialogs,
    selectedLensGroupId: lensGroup,
    singleImage: one,
    lensDbDecision: decision,
    onError: setError,
    onUpdateState: applyProjectState,
  });

  const button = (label: string, onClick: () => void, disabled = none, title?: string) => (
    <button type="button" className="pw-btn" disabled={disabled} title={title} onClick={onClick}>
      <span>{label}</span>
    </button>
  );
  const fact = (label: string, value: string, source?: MetadataValueSource | null) => (
    <>
      <dt>{label}</dt>
      <dd>
        {value === "(missing)" || !value ? "\u2013" : value}
        {source ? <small>{tr(SOURCES[source] ?? source)}</small> : null}
      </dd>
    </>
  );
  const exif = one?.exif;
  const sources = exif?.provenance;

  return (
    <div className="pw-scroll">
      <section className="pw-sec">
        <h2>
          {none
            ? tr("No photo selected")
            : one
              ? tr("Photo {number}", { number: project.images.indexOf(one) + 1 })
              : tr("{count} photos selected", { count: ids.length })}
        </h2>
        <p className="pw-hint">
          {none
            ? tr("Click a row to select it, with Shift or Cmd to select more.")
            : tr("A number typed in a selected row counts for all selected photos.")}
        </p>
        <div className="pw-tools">
          {button(tr("Use"), () => include(true))}
          {button(tr("Leave out"), () => include(false))}
          {button(tr("Remove"), () => void commandActions.images_remove_selected())}
        </div>
      </section>
      <section className="pw-sec">
        <h2>{tr("Order")}</h2>
        <div className="pw-tools">
          {button(tr("Earlier"), () => void commandActions.images_move_selected(-1), !one)}
          {button(tr("Later"), () => void commandActions.images_move_selected(1), !one)}
          {button(tr("By name"), () => void commandActions.images_sort(), false)}
        </div>
      </section>
      <section className="pw-sec">
        <h2>{tr("Exposure")}</h2>
        <div className="pw-tools">
          {button(tr("Same for all"), () => share("exposure_group", true), ids.length < 2)}
          {button(
            tr("Each its own"),
            () => share("exposure_group", false),
            !photos.some((photo) => photo.exposure_group_id),
          )}
        </div>
        <h3>{tr("White balance")}</h3>
        <div className="pw-tools">
          {button(tr("Same for all"), () => share("wb_group", true), ids.length < 2)}
          {button(
            tr("Each its own"),
            () => share("wb_group", false),
            !photos.some((photo) => photo.wb_group_id),
          )}
        </div>
        <h3>{tr("Brackets")}</h3>
        <div className="pw-tools">
          {button(
            tr("Find brackets"),
            () => run("project_auto_detect_brackets"),
            false,
            tr("Groups photos of the same view that were taken with different exposures"),
          )}
        </div>
      </section>
      <section className="pw-sec">
        <h2>{tr("Camera data")}</h2>
        {one ? (
          <dl className="pw-facts">
            {fact(tr("Camera"), metadataDisplayValue(one, "camera"), sources?.model_name)}
            {fact(tr("Lens"), metadataDisplayValue(one, "lens"), sources?.lens_model)}
            {fact(tr("Focal length"), metadataDisplayValue(one, "focal"), sources?.focal_length_mm)}
            {fact(tr("Sensor"), metadataDisplayValue(one, "sensor"), sources?.sensor_width_mm)}
            {fact(tr("Taken"), takenText(exif?.capture_time, locale), sources?.capture_time)}
          </dl>
        ) : null}
        {exif?.issues?.map((issue) => (
          <p key={issue.message} className="pw-hint" data-bad="">
            {issue.message}
          </p>
        ))}
        <div className="pw-tools">
          {button(tr("Change\u2026"), () =>
            setOverride({
              group: null,
              initial: sameOverride(photos.map((photo) => photo.camera_metadata_override)),
            }),
          )}
          {button(
            tr("Take changes back"),
            () =>
              run("project_set_image_camera_override", { image_ids: ids, override_value: null }),
            !photos.some((photo) => photo.camera_metadata_override),
          )}
          {button(tr("Where it comes from\u2026"), () => setExplained(one?.id ?? null), !one)}
          {button(
            tr("Look up again"),
            () => run("project_reapply_camera_metadata", { image_ids: none ? null : ids }),
            false,
            tr("Looks the cameras up in the database again"),
          )}
        </div>
        <h3>{lensGroup ? tr("Lens group {name}", { name: lensGroup }) : tr("Lens group")}</h3>
        {decision ? (
          <p className="pw-hint">
            {decision.status === "matched"
              ? tr("In the lens database: {name}", {
                  name: `${decision.candidate.entry_stable_id}/${decision.candidate.variant_stable_id}`,
                })
              : tr("Not in the lens database: {reason}", { reason: decision.reason })}
          </p>
        ) : null}
        <div className="pw-tools">
          {button(
            tr("Change\u2026"),
            () => setOverride({ group: lensGroup, initial: groupOverride }),
            !lensGroup,
            tr("Camera data for all photos of this lens group"),
          )}
          {button(
            tr("Take changes back"),
            () =>
              run("project_set_lens_group_camera_override", {
                lens_group_id: lensGroup,
                override_value: null,
              }),
            !groupOverride,
          )}
          {button(tr("Find in database\u2026"), () => void lensDb.autoMatchLensDb(), !lensGroup)}
          {button(
            tr("Save to database\u2026"),
            () => void lensDb.saveLensGroupToLensDb(),
            !lensGroup,
          )}
          {button(tr("Forget the match"), () => void lensDb.clearLensDbDecision(), !decision)}
        </div>
      </section>
      <section className="pw-sec">
        <h2>{tr("Position from the camera")}</h2>
        <Checkbox
          checked={placement?.enabled ?? true}
          label={tr("Start from the camera's directions")}
          title={tr("Drones, phones and some cameras store where they looked")}
          onChange={(enabled) => run("project_set_metadata_placement_project_enabled", { enabled })}
        />
        <Checkbox
          checked={
            none ? false : mixed(ids.map((id) => placement?.images[String(id)]?.enabled !== false))
          }
          label={tr("Also for the selected photos")}
          disabled={none || placement?.enabled === false}
          onChange={(enabled) =>
            run("project_set_metadata_placement_image_enabled", { image_ids: ids, enabled })
          }
        />
        {one ? (
          <p className="pw-hint" title={prior?.prior?.tags_used?.join(", ")}>
            {prior?.prior
              ? tr("Turn {yaw}°, up {pitch}°, rotated {roll}°, {source}", {
                  yaw: fmtMetaNumber(prior.prior.yaw_deg) || "\u2013",
                  pitch: fmtMetaNumber(prior.prior.pitch_deg) || "\u2013",
                  roll: fmtMetaNumber(prior.prior.roll_deg) || "\u2013",
                  source: tr(PLACE_SOURCES[prior.prior.source_kind] ?? k("from the photo")),
                })
              : tr("This photo stores no direction.")}
          </p>
        ) : null}
        {prior?.warning ? (
          <p className="pw-hint" data-bad="">
            {prior.warning}
          </p>
        ) : null}
        <h3 title={placement?.detection_reason ?? undefined}>
          {tr("Match only photos that should overlap")}
        </h3>
        <Segmented<MetadataPlacementModeV1>
          label={tr("Match only photos that should overlap")}
          className="pw-wide"
          choices={[
            { value: "auto", label: tr("Automatic") },
            { value: "on", label: tr("Always") },
            { value: "off", label: tr("Never") },
          ]}
          value={placement?.already_positioned_mode ?? "auto"}
          onChange={(mode) =>
            run("project_set_metadata_placement_already_positioned_mode", { mode })
          }
        />
        {placement?.detection_reason ? (
          <p className="pw-hint">{placement.detection_reason}</p>
        ) : null}
        <div className="pw-tools">
          {button(tr("Line up again"), props.onAlign, placement?.enabled === false)}
        </div>
        <Checkbox
          checked={none ? false : mixed(photos.map((photo) => photo.viewpoint_correction))}
          label={tr("Taken from another spot")}
          title={tr("Corrects the viewpoint of a flat subject, such as a wall or the floor")}
          disabled={none}
          onChange={(enabled) =>
            run("project_set_images_viewpoint_correction", { image_ids: ids, enabled })
          }
        />
      </section>
      <section className="pw-sec">
        <h2>{tr("File")}</h2>
        <div className="pw-tools">
          {button(
            tr("Open"),
            () => {
              if (!one) return;
              appInvoke("open_path", { path: one.image.path }).catch((error: unknown) =>
                setError(String(error)),
              );
            },
            !one,
          )}
          {button(
            tr("Show in folder"),
            () => void commandActions.images_open_containing_folder(),
            !one,
          )}
        </div>
      </section>

      <CameraOverrideDialog
        open={override !== null}
        title={override?.group ? tr("Camera data of the lens group") : tr("Camera data")}
        initialValue={override?.initial}
        onCancel={() => setOverride(null)}
        onApply={async (value) => {
          if (!override) return;
          const state = override.group
            ? await commits.run("project_set_lens_group_camera_override", {
                lens_group_id: override.group,
                override_value: value,
              })
            : await commits.run("project_set_image_camera_override", {
                image_ids: ids,
                override_value: value,
              });
          if (state) setOverride(null);
        }}
      />
      <MetadataExplainModal
        openImageId={explained}
        images={project.images}
        lensGroupOverrides={groupOverrides}
        tr={tr}
        onClose={() => setExplained(null)}
        metadataDisplayValue={metadataDisplayValue}
        metadataRawValue={metadataRawValue}
        metadataSourceLabel={metadataSourceLabel}
        overridePromptValue={overridePromptValue}
        fmtMetaNumber={fmtMetaNumber}
      />
      <LensDbReviewModal
        review={lensDb.lensDbReview}
        selectedLensGroupId={lensGroup}
        tr={tr}
        onClose={() => lensDb.setLensDbReview(null)}
        onSelectCandidate={(index) =>
          lensDb.setLensDbReview((prev) => (prev ? { ...prev, selected_idx: index } : prev))
        }
        onPersistNoMatch={() => void lensDb.persistLensDbNoMatch()}
        onApplyMatch={() => void lensDb.applyLensDbMatch()}
      />
      <LensDbSaveModal
        open={lensDb.lensDbSaveOpen}
        draft={lensDb.lensDbSaveDraft}
        context={lensDb.lensDbSaveContext}
        preview={lensDb.lensDbSavePreview}
        busy={lensDb.lensDbSaveBusy}
        error={lensDb.lensDbSaveError}
        tr={tr}
        onClose={() => lensDb.closeLensDbSave()}
        onDraftChange={lensDb.setLensDbSaveDraft}
        onPreview={lensDb.previewLensDbSave}
        onCommit={lensDb.commitLensDbSave}
      />
      <LensDbSaveAuditNotice audit={lensDb.lensDbSaveAudit} tr={tr} />
    </div>
  );
}
