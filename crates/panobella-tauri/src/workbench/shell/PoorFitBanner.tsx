import React from "react";
import { useTr } from "../../i18n";
import { PtButton } from "../widgets/PtButton";

/**
 * Non-blocking notice: raised after an align job whose solve landed poorly (the
 * pipeline's run-report warning, surfaced by the backend as a structured
 * job-result flag). The dismissal persists per solve (usePoorFitNotice).
 */
export function PoorFitBanner(props: { message: string; onDismiss: () => void }) {
  const tr = useTr();
  return (
    <div className="pt-poor-fit-banner" role="status" data-testid="poor-fit-banner">
      <span className="pt-poor-fit-banner-message">{props.message}</span>
      <div className="pt-poor-fit-banner-actions">
        <PtButton onClick={props.onDismiss} title={tr("Dismisses this notice for this solve.")}>
          {tr("Dismiss")}
        </PtButton>
      </div>
    </div>
  );
}
