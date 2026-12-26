import React from "react";
import type { PlanarSuggestion } from "../../app/types";
import { useTr } from "../../i18n";
import { PtButton } from "../widgets/PtButton";

/**
 * Non-blocking suggestion banner: raised
 * after an align job whose rotation-only solve landed poorly (the
 * pipeline's run-report warning, surfaced by the backend as a structured
 * job-result flag). Offers the switch to PlanarMosaic — explicit user
 * intent only, never an automatic mode change — plus a dismissal that
 * persists per solve (usePlanarSuggestion).
 */
export function PlanarSuggestionBanner(props: {
  suggestion: PlanarSuggestion;
  message: string;
  onDismiss: () => void;
  onSwitchToPlanarMosaic: () => void;
}) {
  const tr = useTr();
  return (
    <div className="pt-planar-banner" role="status" data-testid="planar-suggestion-banner">
      <span className="pt-planar-banner-message">{props.message}</span>
      <div className="pt-planar-banner-actions">
        <PtButton
          onClick={props.onSwitchToPlanarMosaic}
          title={tr("Switches the project to PlanarMosaic mode; re-align afterwards.")}
        >
          {tr("Switch to PlanarMosaic")}
        </PtButton>
        <PtButton onClick={props.onDismiss} title={tr("Dismisses this suggestion for this solve.")}>
          {tr("Dismiss")}
        </PtButton>
      </div>
    </div>
  );
}
