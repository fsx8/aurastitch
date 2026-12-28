/** How the camera turned light into brightness: for a lens, for one photo,
 * and measured from an exposure series. */

import React from "react";
import { useAppStore } from "../../../../app/store";
import type {
  PanobellaProjectV1,
  LensGroupV1,
  ProjectStateResponse,
  ResponseCurveAssetV1,
  ResponseCurveSelectionV1,
} from "../../../../app/types";
import { useTr } from "../../../../i18n";
import { errorMessage } from "../../../../lib/errors";
import { appInvoke } from "../../../../runtime";
import { CurvePlot } from "../../../panels/exposure/CurvePlot";
import type { EditorCommits } from "../../../panoramaEditor/useEditorCommits";
import { Choice } from "../fields";

export function CameraCurve(props: {
  project: PanobellaProjectV1;
  lens: LensGroupV1 | null;
  commits: EditorCommits;
}) {
  const tr = useTr();
  const { project, lens, commits } = props;
  const applyProjectState = useAppStore((state) => state.applyProjectState);
  const setError = useAppStore((state) => state.setError);
  const [photo, setPhoto] = React.useState("");
  const [measuring, setMeasuring] = React.useState(false);
  const curves = project.response_curves ?? [];
  const series = project.images.find(({ bracket_id }) => bracket_id)?.bracket_id;
  if (!lens) return null;

  const options: Array<[string, string]> = [
    ["auto", tr("Automatic")],
    ["linear", tr("None (linear)")],
    ...curves.map(({ id, name }): [string, string] => [`curve:${id}`, name]),
  ];
  const args = (choice: string) => ({
    selection_mode: choice.startsWith("curve:") ? "explicit" : choice,
    asset_id: choice.startsWith("curve:") ? choice.slice(6) : null,
  });
  const ofLens = valueOf(project.lens_group_response_curves?.[lens.id]);
  const shown = curves.find(({ id }) => ofLens === `curve:${id}`);

  const measure = async () => {
    if (!series) return;
    setMeasuring(true);
    try {
      const { estimate } = await appInvoke<{ estimate: { asset: ResponseCurveAssetV1 } }>(
        "project_estimate_response_curve",
        { bracket_id: series },
      );
      applyProjectState(
        await appInvoke<ProjectStateResponse>("project_store_response_curve_asset", {
          asset: estimate.asset,
        }),
      );
      await commits.run("project_set_lens_group_response_curve", {
        lens_group_id: lens.id,
        ...args(`curve:${estimate.asset.id}`),
      });
    } catch (error) {
      setError(errorMessage(error));
    }
    setMeasuring(false);
  };

  return (
    <>
      <Choice
        label={tr("Camera curve")}
        title={tr("How the camera turns light into brightness (response curve)")}
        value={ofLens}
        options={options}
        onChange={(choice) =>
          void commits.run("project_set_lens_group_response_curve", {
            lens_group_id: lens.id,
            ...args(choice),
          })
        }
      />
      {shown?.channels.channels === "mono" ? (
        <div className="pw-curve">
          <CurvePlot samples={shown.channels.samples} width={240} height={110} label={shown.name} />
        </div>
      ) : null}
      <Choice
        label={tr("Another one for")}
        value={photo}
        options={[
          ["", tr("No photo")],
          ...project.images.map(({ id }, index): [string, string] => [
            String(id),
            tr("Photo {number}", { number: index + 1 }),
          ]),
        ]}
        onChange={setPhoto}
      />
      {photo === "" ? null : (
        <Choice
          label={tr("Its curve")}
          value={valueOf(project.image_response_curves?.[photo])}
          options={options}
          onChange={(choice) =>
            void commits.run("project_set_image_response_curve", {
              image_id: Number(photo),
              ...args(choice),
            })
          }
        />
      )}
      <button
        type="button"
        className="pw-btn"
        disabled={!series || measuring}
        title={series ? undefined : tr("Needs an exposure series: see Colour and tone.")}
        onClick={() => void measure()}
      >
        {measuring ? tr("Measuring…") : tr("Measure from a series")}
      </button>
    </>
  );
}

function valueOf(choice: ResponseCurveSelectionV1 | undefined): string {
  if (!choice) return "auto";
  return typeof choice === "string" ? choice : `curve:${choice.explicit.asset_id}`;
}
