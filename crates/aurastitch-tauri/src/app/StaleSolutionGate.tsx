import React from "react";
import { useTr } from "../i18n";
import { PtAlert } from "../workbench/widgets/PtAlert";
import { useWarningAck } from "./hooks/useWarningAck";
import type { PreferencesV1, ProjectStateResponse } from "./types";

/**
 * Stale-solution warning: preview or create while the stored camera
 * solution is stale ("control points have been modified but not optimized").
 * OK proceeds, Cancel aborts; "Do not show
 * this again" persists through E1's `useWarningAck`.
 *
 * `solution_stale` is computed backend-side on every state response
 * (`session::solution_stale_flag`), so this needs no client hash logic.
 */

export type StaleGatePurpose = "preview" | "create";

const WARNING_ID = "cp_modified_not_optimized";

type UseStaleSolutionGateArgs = {
  prefsDraft: PreferencesV1 | null;
  projectState: ProjectStateResponse | null;
  setPrefsDraft: (value: PreferencesV1) => void;
  setProjectState: (
    updater: (prev: ProjectStateResponse | null) => ProjectStateResponse | null
  ) => void;
  setError: (message: string | null) => void;
};

export function useStaleSolutionGate(args: UseStaleSolutionGateArgs) {
  const tr = useTr();
  const { acknowledged, acknowledge } = useWarningAck(WARNING_ID, args);

  const pendingRef = React.useRef<((proceed: boolean) => void) | null>(null);
  const [open, setOpen] = React.useState(false);
  const [dontShowAgain, setDontShowAgain] = React.useState(false);

  /** True when the caller may proceed (no stale solution or warning acked). */
  const gate = React.useCallback(
    async (purpose: StaleGatePurpose): Promise<boolean> => {
      if (!args.projectState?.solution_stale) return true;
      if (acknowledged) return true;
      void purpose;
      return new Promise<boolean>((resolve) => {
        pendingRef.current = resolve;
        setDontShowAgain(false);
        setOpen(true);
      });
    },
    [acknowledged, args.projectState?.solution_stale]
  );

  const settle = (proceed: boolean) => {
    setOpen(false);
    if (dontShowAgain) void acknowledge();
    pendingRef.current?.(proceed);
    pendingRef.current = null;
  };

  const alert = (
    <PtAlert
      open={open}
      kind="question"
      title={tr("The alignment is out of date")}
      message={tr(
        "Control points or photos were edited after the photos were last aligned. Run the optimizer to include the edits, or continue with the alignment as it is."
      )}
      buttons={[
        { label: tr("Cancel"), onClick: () => settle(false) },
        { label: tr("Continue"), variant: "primary", onClick: () => settle(true) },
      ]}
      dontShowAgain={{
        checked: dontShowAgain,
        onChange: setDontShowAgain,
        label: tr("Skip this question from now on"),
      }}
      onClose={() => settle(false)}
    />
  );

  /** Ref indirection so command actions stay memo-stable. Assigned in an
   * effect (refs are not written during render); command actions only read
   * the gate at event time, after effects have run. */
  const gateRef = React.useRef(gate);
  React.useEffect(() => {
    gateRef.current = gate;
  }, [gate]);

  return { gate, gateRef, alert };
}
