import React from "react";
import { Modal } from "../../../components/dialogs/Modal";
import type { I18nVars } from "../../../i18n";

type LensGroupLike = { id?: unknown } | null | undefined;

export function CreateFromLensGroupModal(props: {
  open: boolean;
  lensGroups: LensGroupLike[];
  lensGroupId: string;
  profileName: string;
  error: string | null;
  tr: (key: string, vars?: I18nVars) => string;
  onClose: () => void;
  onCreate: () => void;
  onChangeLensGroupId: (value: string) => void;
  onChangeProfileName: (value: string) => void;
}) {
  return (
    <Modal
      open={props.open}
      title={props.tr("New lens profile from lens group")}
      onClose={props.onClose}
      footer={
        <>
          <button onClick={props.onClose} className="btn btn-ghost btn-sm">
            {props.tr("Cancel")}
          </button>
          <button onClick={props.onCreate} className="btn btn-primary btn-sm">
            {props.tr("Create")}
          </button>
        </>
      }
    >
      {props.lensGroups.length === 0 ? (
        <div className="text-base-content/60 text-sm">
          {props.tr("No lens groups available in this project.")}
        </div>
      ) : (
        <div className="flex flex-col gap-3">
          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">
              {props.tr("Lens group")}
            </span>
            <select
              className="select select-bordered mt-1 w-full"
              value={props.lensGroupId}
              onChange={(event) => props.onChangeLensGroupId(event.target.value)}
            >
              {props.lensGroups.map((group) => (
                <option key={String(group?.id ?? "")} value={String(group?.id ?? "")}>
                  {String(group?.id ?? "")}
                </option>
              ))}
            </select>
          </label>
          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">
              {props.tr("Profile name")}
            </span>
            <input
              className="input input-bordered mt-1 w-full"
              value={props.profileName}
              onChange={(event) => props.onChangeProfileName(event.target.value)}
            />
          </label>
          {props.error ? <div className="text-error text-sm">{props.error}</div> : null}
        </div>
      )}
    </Modal>
  );
}
