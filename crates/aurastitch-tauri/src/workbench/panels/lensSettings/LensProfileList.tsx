import type React from "react";
import type { LensProfileV1 } from "../../../app/types";
import { useTr } from "../../../i18n";
import { TrashIcon } from "../../icons";
import { PtButton } from "../../widgets/PtButton";
import type { LensTools } from "./useLensTools";

/** The profiles of the project, with what can be done to the chosen one. */
export function LensProfileList(props: {
  profiles: LensProfileV1[];
  selectedId: string | null;
  onSelect: (id: string | null) => void;
  tools: LensTools;
  /** More buttons for the chosen profile. */
  children?: React.ReactNode;
}) {
  const tr = useTr();
  const { profiles, selectedId, onSelect, tools } = props;
  return (
    <>
      <div className="pt-field-label">{tr("Lens profile:")}</div>
      <div className="pt-lens-profile-list" role="listbox" aria-label={tr("Lens profile")}>
        <button
          type="button"
          role="option"
          aria-selected={selectedId === null}
          className={selectedId === null ? "pt-lensdb-row pt-lensdb-row-selected" : "pt-lensdb-row"}
          onClick={() => onSelect(null)}
          title={tr("The lens-group defaults used when no profile is applied.")}
        >
          {tr("Global lens profile")}
        </button>
        {profiles.map((profile) => {
          const bindingStatus = tools.status?.lens_groups?.find(
            (g) => g.binding?.profile_id === profile.id,
          )?.status;
          return (
            <button
              key={profile.id}
              type="button"
              role="option"
              aria-selected={selectedId === profile.id}
              className={
                selectedId === profile.id ? "pt-lensdb-row pt-lensdb-row-selected" : "pt-lensdb-row"
              }
              onClick={() => onSelect(profile.id)}
              title={
                bindingStatus
                  ? tr("Binding status: {status}", { status: bindingStatus })
                  : (profile.name ?? profile.id)
              }
            >
              {profile.name ?? profile.id}
            </button>
          );
        })}
      </div>
      <div className="pt-lens-profile-actions">
        <PtButton
          ariaLabel={tr("Add lens profile")}
          title={tr("New lens profile from lens group")}
          onClick={() => tools.setCreateFromGroupOpen(true)}
        >
          +
        </PtButton>
        {/* Rename rides the shared prompt flow for the selected profile. */}
        {selectedId ? (
          <PtButton
            title={tr("Rename the selected lens profile.")}
            onClick={() => {
              void tools.handleRenameSelected();
            }}
          >
            {tr("Rename")}
          </PtButton>
        ) : null}
        <PtButton
          ariaLabel={tr("Remove selected lens profile")}
          title={
            selectedId
              ? tr("Remove the selected lens profile from the project.")
              : tr("Select a profile to remove it.")
          }
          disabled={!selectedId}
          onClick={() => {
            void tools.handleRemoveSelected();
          }}
        >
          <TrashIcon size={14} />
        </PtButton>
        {props.children}
      </div>
    </>
  );
}
