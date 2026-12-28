import type { PanobellaProjectV1, LensProfileV1 } from "../../../app/types";
import { useTr } from "../../../i18n";
import { PtButton } from "../../widgets/PtButton";
import { LensDbReviewModal } from "../sourceImages/LensDbReviewModal";
import { LensDbSaveAuditNotice, LensDbSaveModal } from "../sourceImages/LensDbSaveModal";
import { MetadataExplainModal } from "../sourceImages/MetadataExplainModal";
import {
  fmtMetaNumber,
  metadataDisplayValue,
  metadataRawValue,
  metadataSourceLabel,
  overridePromptValue,
} from "../sourceImages/metadataHelpers";
import { CreateFromLensGroupModal } from "./CreateFromLensGroupModal";
import { LensProfilesBindingsSection } from "./LensProfilesBindingsSection";
import { LensProfilesCalibrationSection } from "./LensProfilesCalibrationSection";
import { lensProfileSourceLabel } from "./lensProfilesUtils";
import type { LensTools as Tools } from "./useLensTools";

/** Lens database, profile bindings and calibration. */
export function LensTools({ tools }: { tools: Tools }) {
  const tr = useTr();
  return (
    <>
      <div className="pt-lens-extras-db">
        <div className="pt-field-label">{tr("Lens database (this lens group)")}</div>
        <div className="pt-lens-extras-actions">
          <PtButton
            disabled={!tools.referenceGroupId}
            onClick={() => void tools.lensDbFlow.autoMatchLensDb()}
            title={tr("Match this lens group against the user lens database.")}
          >
            {tr("Auto-match")}
          </PtButton>
          <PtButton
            disabled={!tools.referenceGroupId || !tools.referenceImage?.exif}
            onClick={() => void tools.lensDbFlow.saveLensGroupToLensDb()}
            title={tr("Save this lens group's parameters into the user lens database.")}
          >
            {tr("Save to lens database")}
          </PtButton>
          <PtButton
            disabled={!tools.lensDbDecision}
            onClick={() => void tools.lensDbFlow.clearLensDbDecision()}
            title={tr("Clear the stored lens-DB decision for this lens group.")}
          >
            {tr("Clear decision")}
          </PtButton>
          {tools.lensDbDecision ? (
            <span className="pt-lens-decision">
              {tools.lensDbDecision.status === "matched"
                ? `${tools.lensDbDecision.candidate.entry_stable_id}/${tools.lensDbDecision.candidate.variant_stable_id}`
                : tr("no match stored")}
            </span>
          ) : null}
        </div>
      </div>
      <LensProfilesBindingsSection
        tr={tr}
        selectedProfile={(tools.selectedProfile as LensProfileV1 | null) ?? null}
        profiles={tools.sortedProfiles as LensProfileV1[]}
        lensGroups={tools.viewLensGroups}
        bindings={tools.bindings}
        statusByLensGroupId={tools.statusByLensGroupIdMap}
        outOfSyncLensGroupIds={tools.outOfSyncLensGroupIdList}
        sourceLabel={(source) => lensProfileSourceLabel(tr, source)}
        onApplySelectedToAll={() => {
          void tools.handleApplySelectedToAll();
        }}
        onReapplyOutOfSync={() => {
          void tools.handleReapplyOutOfSync();
        }}
        onApplyProfileToLensGroup={(lensGroupId, profileId, locked) => {
          void tools.handleApplyProfileToLensGroup(lensGroupId, profileId, locked);
        }}
        onReapplyLensGroupBinding={(lensGroupId) => {
          void tools.handleReapplyLensGroupBinding(lensGroupId);
        }}
        onToggleLensGroupLock={(lensGroupId, profileId, locked) => {
          void tools.handleToggleLensGroupLock(lensGroupId, profileId, locked);
        }}
      />
      <LensProfilesCalibrationSection
        tr={tr}
        lensGroups={tools.lensGroups}
        calibLensGroupId={tools.calibLensGroupId}
        onChangeCalibLensGroupId={(value) => {
          tools.setCalibLensGroupId(value);
          tools.setCalibResult(null);
          tools.setCalibJustApplied(false);
        }}
        calibPreset={tools.calibPreset}
        onChangeCalibPreset={tools.setCalibPreset}
        onSolveCalibration={() => {
          void tools.handleSolveCalibration();
        }}
        calibResult={tools.calibResult}
        calibName={tools.calibName}
        onChangeCalibName={tools.setCalibName}
        calibApplyAfterSave={tools.calibApplyAfterSave}
        onChangeCalibApplyAfterSave={tools.setCalibApplyAfterSave}
        onSaveProfile={() => {
          void tools.handleSaveCalibrationProfile();
        }}
        calibJustApplied={tools.calibJustApplied}
        onRollbackCalibration={() => {
          void tools.handleRollbackCalibration();
        }}
      />
    </>
  );
}

/** The dialogs that these tools open. */
export function LensToolDialogs({ project, tools }: { project: PanobellaProjectV1; tools: Tools }) {
  const tr = useTr();
  return (
    <>
      <CreateFromLensGroupModal
        open={tools.createFromGroupOpen}
        lensGroups={tools.lensGroups}
        lensGroupId={tools.createFromLensGroupId}
        profileName={tools.createFromLensGroupName}
        error={tools.createFromLensGroupError}
        tr={tr}
        onClose={() => tools.setCreateFromGroupOpen(false)}
        onChangeLensGroupId={tools.setCreateFromLensGroupId}
        onChangeProfileName={tools.setCreateFromLensGroupName}
        onCreate={() => {
          void tools.handleCreateFromLensGroup();
        }}
      />

      <MetadataExplainModal
        openImageId={tools.explainImageId}
        images={project.images}
        lensGroupOverrides={project.lens_group_camera_overrides ?? {}}
        tr={tr}
        onClose={() => tools.setExplainImageId(null)}
        metadataDisplayValue={metadataDisplayValue}
        metadataRawValue={metadataRawValue}
        metadataSourceLabel={metadataSourceLabel}
        overridePromptValue={overridePromptValue}
        fmtMetaNumber={fmtMetaNumber}
      />

      <LensDbReviewModal
        review={tools.lensDbFlow.lensDbReview}
        selectedLensGroupId={tools.referenceGroupId}
        tr={tr}
        onClose={() => tools.lensDbFlow.setLensDbReview(null)}
        onSelectCandidate={(index) =>
          tools.lensDbFlow.setLensDbReview((prev) =>
            prev ? { ...prev, selected_idx: index } : prev,
          )
        }
        onPersistNoMatch={() => void tools.lensDbFlow.persistLensDbNoMatch()}
        onApplyMatch={() => void tools.lensDbFlow.applyLensDbMatch()}
      />

      <LensDbSaveModal
        open={tools.lensDbFlow.lensDbSaveOpen}
        draft={tools.lensDbFlow.lensDbSaveDraft}
        context={tools.lensDbFlow.lensDbSaveContext}
        preview={tools.lensDbFlow.lensDbSavePreview}
        busy={tools.lensDbFlow.lensDbSaveBusy}
        error={tools.lensDbFlow.lensDbSaveError}
        tr={tr}
        onClose={() => {
          tools.lensDbFlow.closeLensDbSave();
        }}
        onDraftChange={tools.lensDbFlow.setLensDbSaveDraft}
        onPreview={tools.lensDbFlow.previewLensDbSave}
        onCommit={tools.lensDbFlow.commitLensDbSave}
      />
      <LensDbSaveAuditNotice audit={tools.lensDbFlow.lensDbSaveAudit} tr={tr} />
    </>
  );
}
