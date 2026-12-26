import React from "react";
import { useTr } from "../../i18n";
import { collectHiddenAdvancedIndicators } from "../../uiMode";
import type { UiMode } from "../../uiMode";
import { PtAlert } from "../../workbench/widgets/PtAlert";
import type { PreferencesV1, ProjectStateResponse } from "../types";
import { useWarningAck } from "./useWarningAck";

/**
 * Switching to Simple mode hides the advanced
 * sidebar panels. The switch does NOT reset settings —
 * the documented no-data-loss deviation. The dialog lists the
 * `collectHiddenAdvancedIndicators` inventory (advanced state that stays
 * active while hidden), and OK merely switches the mode. Switching back to
 * Advanced is immediate and lossless (no warning).
 *
 * "Do not show again" persists through E1's useWarningAck, keyed
 * `simple_mode_hidden_advanced`.
 */

const WARNING_ID = "simple_mode_hidden_advanced";

/** Sidebar panels visible in Simple mode: the Project-Assistant-centric
 * wizard flow. */
export const SIMPLE_MODE_PANELS: readonly string[] = [
  "project_assistant",
  "source_images",
  "preview",
  "create_panorama",
];

export function isSimpleModePanel(tabId: string): boolean {
  return SIMPLE_MODE_PANELS.includes(tabId);
}

type UseUiModeGateArgs = {
  prefsDraft: PreferencesV1 | null;
  projectState: ProjectStateResponse | null;
  setPrefsDraft: (value: PreferencesV1) => void;
  setProjectState: (
    updater: (prev: ProjectStateResponse | null) => ProjectStateResponse | null,
  ) => void;
  setError: (message: string | null) => void;
  persistUiMode: (mode: UiMode) => Promise<void>;
};

export function useUiModeGate(args: UseUiModeGateArgs) {
  const tr = useTr();
  const { acknowledged, acknowledge } = useWarningAck(WARNING_ID, args);

  const pendingRef = React.useRef<((applied: UiMode | null) => void) | null>(null);
  const [open, setOpen] = React.useState(false);
  const [dontShowAgain, setDontShowAgain] = React.useState(false);

  const indicators = React.useMemo(
    () => collectHiddenAdvancedIndicators(args.projectState?.project ?? null),
    [args.projectState?.project],
  );

  /** Resolves to the applied mode, or null when the user cancelled the mode-switch
   * dialog (the mode is unchanged). */
  const requestUiMode = React.useCallback(
    async (mode: UiMode): Promise<UiMode | null> => {
      if (mode !== "simple") {
        // Advanced is lossless both ways — switch immediately.
        await args.persistUiMode(mode);
        return mode;
      }
      if (acknowledged) {
        await args.persistUiMode(mode);
        return mode;
      }
      // First switch (no ack yet): raise the mode-switch pattern. With no hidden
      // advanced state the dialog still explains the reduced sidebar once.
      return new Promise<UiMode | null>((resolve) => {
        pendingRef.current = resolve;
        setDontShowAgain(false);
        setOpen(true);
      });
    },
    [acknowledged, args],
  );

  const settle = async (proceed: boolean) => {
    setOpen(false);
    let applied: UiMode | null = null;
    if (proceed) {
      await args.persistUiMode("simple");
      applied = "simple";
    }
    // The ack lands after the mode switch; both reads are call-time store
    // reads (useWarningAck), so the two writes compose instead of racing.
    if (dontShowAgain) await acknowledge();
    const resolve = pendingRef.current;
    pendingRef.current = null;
    resolve?.(applied);
  };

  const alert = (
    <PtAlert
      open={open}
      kind="question"
      title={tr("Hide the advanced panels?")}
      message={
        tr(
          "Simple mode shows the Project Assistant workflow only. Switching never resets or loses project data — your advanced settings stay active and are restored with Advanced mode.",
        ) +
        (indicators.length > 0
          ? `\n\n${tr("Currently active advanced settings that remain in effect:")}\n${indicators
              .map((indicator) => `• ${indicator.label}: ${indicator.detail}`)
              .join("\n")}`
          : "")
      }
      buttons={[
        { label: tr("Cancel"), onClick: () => void settle(false) },
        { label: tr("OK"), variant: "primary", onClick: () => void settle(true) },
      ]}
      dontShowAgain={{
        checked: dontShowAgain,
        onChange: setDontShowAgain,
        label: tr("Skip this question from now on"),
      }}
      onClose={() => void settle(false)}
    />
  );

  return { requestUiMode, alert, indicators };
}
