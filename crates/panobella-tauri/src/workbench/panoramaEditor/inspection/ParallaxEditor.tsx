import React from "react";
import { useAppStore } from "../../../app/store";
import type {
  PanobellaProjectV1,
  ParallaxSettingsV1,
  ProjectStateResponse,
} from "../../../app/types";
import { useTr } from "../../../i18n";
import { errorMessage } from "../../../lib/errors";
import { appInvoke } from "../../../runtime";
import { DEFAULT_PARALLAX_SETTINGS, normalizeParallax } from "./parallax";
import { ParallaxPanel } from "./ParallaxPanel";
import { ParallaxRectDialog } from "./ParallaxRectDialog";

/** Parallax planes with their unsaved draft. */
export function ParallaxEditor({
  project,
  always = false,
}: {
  project: PanobellaProjectV1;
  /** Also in Simple mode, which the Picture window does not know. */
  always?: boolean;
}) {
  const tr = useTr();
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const simpleMode = useAppStore(
    (store) =>
      (store.projectState?.preferences?.ui_mode ?? store.prefsDraft?.ui_mode ?? "advanced") ===
      "simple",
  );
  const parallax: ParallaxSettingsV1 = project.parallax ?? DEFAULT_PARALLAX_SETTINGS;
  const [parallaxDraft, setParallaxDraft] = React.useState<ParallaxSettingsV1>(
    normalizeParallax(parallax),
  );
  const parallaxKey = React.useMemo(() => JSON.stringify(parallax), [parallax]);
  React.useEffect(() => {
    setParallaxDraft(normalizeParallax(parallax));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [parallaxKey]);
  const [rectDialog, setRectDialog] = React.useState<{
    planeIndex: number;
    u0: string;
    v0: string;
    u1: string;
    v1: string;
  } | null>(null);

  return (
    <>
      <ParallaxRectDialog
        dialog={rectDialog}
        parallaxDraft={parallaxDraft}
        setParallaxDraft={setParallaxDraft}
        setDialog={setRectDialog}
        tr={tr}
      />
      <ParallaxPanel
        simpleMode={simpleMode && !always}
        parallaxDraft={parallaxDraft}
        setParallaxDraft={setParallaxDraft}
        onOpenRectDialog={(planeIndex) =>
          setRectDialog({ planeIndex, u0: "0.25", v0: "0.25", u1: "0.75", v1: "0.75" })
        }
        onSave={() => {
          void (async () => {
            try {
              const state = await appInvoke<ProjectStateResponse>("project_set_parallax", {
                parallax: normalizeParallax(parallaxDraft),
              });
              applyProjectState(state);
            } catch (error) {
              setError(errorMessage(error));
            }
          })();
        }}
      />
    </>
  );
}
