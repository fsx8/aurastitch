import React from "react";
import type { ParallaxSettingsV1 } from "../../../app/types";
import { Modal } from "../../../components/dialogs/Modal";
import type { I18nVars } from "../../../i18n";
import { appendPlaneRegion, buildRectRegion, type ParallaxRectDialogState } from "./parallax";

type ParallaxRectDialogProps = {
  dialog: ParallaxRectDialogState | null;
  parallaxDraft: ParallaxSettingsV1;
  setParallaxDraft: React.Dispatch<React.SetStateAction<ParallaxSettingsV1>>;
  setDialog: React.Dispatch<React.SetStateAction<ParallaxRectDialogState | null>>;
  tr: (key: string, vars?: I18nVars) => string;
};

export function ParallaxRectDialog({
  dialog,
  parallaxDraft,
  setParallaxDraft,
  setDialog,
  tr,
}: ParallaxRectDialogProps) {
  const values = dialog
    ? [dialog.u0, dialog.v0, dialog.u1, dialog.v1].map((value) => Number(value))
    : [];
  const dialogIsValid = !!dialog && values.every((value) => Number.isFinite(value));

  return (
    <Modal
      open={!!dialog}
      title={tr("Add parallax rect region")}
      onClose={() => setDialog(null)}
      footer={
        dialog ? (
          <>
            <button onClick={() => setDialog(null)} className="text-xs">
              {tr("Cancel")}
            </button>
            <button
              disabled={!dialogIsValid}
              onClick={() => {
                if (!dialogIsValid) return;
                const [u0, v0, u1, v1] = values;
                setParallaxDraft(
                  appendPlaneRegion(
                    parallaxDraft,
                    dialog.planeIndex,
                    buildRectRegion({ u0, v0, u1, v1 }),
                  ),
                );
                setDialog(null);
              }}
              className="text-xs"
            >
              {tr("Add region")}
            </button>
          </>
        ) : null
      }
    >
      {dialog ? (
        <>
          <div className="text-base-content/70 text-xs">
            {tr("Coordinates are normalized output UV (0..1).")}
          </div>
          <div className="mt-3 grid gap-2.5 md:grid-cols-2">
            {(
              [
                ["u0", "u0"],
                ["v0", "v0"],
                ["u1", "u1"],
                ["v1", "v1"],
              ] as const
            ).map(([label, key]) => (
              <label key={key} className="text-base-content/70 text-xs">
                {label}
                <input
                  value={dialog[key]}
                  onChange={(event) => setDialog({ ...dialog, [key]: event.target.value })}
                  className="input input-bordered mt-1.5 w-full"
                />
              </label>
            ))}
          </div>
          {!dialogIsValid ? (
            <div className="text-error mt-2.5 text-xs">{tr("All values must be numbers.")}</div>
          ) : null}
        </>
      ) : null}
    </Modal>
  );
}
