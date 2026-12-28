import React from "react";
import type { PanobellaProjectV1 } from "../../../app/types";
import { useTr } from "../../../i18n";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";

/** Without seams, or with the simple ones, a choice of photos has no effect.
 * One button changes that. */
export function TurnOnSeams(props: {
  project: PanobellaProjectV1;
  commits: EditorCommits;
  primary?: boolean;
}) {
  const tr = useTr();
  const [busy, setBusy] = React.useState(false);
  const { photometric } = props.project;
  return (
    <>
      <p>
        {photometric.seam === "on"
          ? tr("The simple seams used here do not follow a choice of photos.")
          : tr("The photos are mixed here without seams, so no single photo can be chosen.")}
      </p>
      <button
        type="button"
        className={props.primary ? "pw-btn pw-primary" : "pw-btn"}
        disabled={busy}
        onClick={async () => {
          setBusy(true);
          await props.commits.run("project_set_photometric", {
            settings: { ...photometric, seam: "on", seam_mode: "graphcut" },
          });
          setBusy(false);
        }}
      >
        {photometric.seam === "on" ? tr("Use the best seams") : tr("Turn on seams")}
      </button>
    </>
  );
}
