/** The settings of the Seams mode. */

import type { ProjectStateResponse } from "../../../app/types";
import { useTr } from "../../../i18n";
import { constraintCanvasIsStale } from "../../panoramaEditor/seam/seamTool";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { LiveSlider } from "../controls/LiveSlider";
import { Segmented } from "../controls/Segmented";
import { useSeamState } from "./seamState";
import { spotSizes } from "./spotSizes";
import { TurnOnSeams } from "./TurnOnSeams";

export function SeamsColumn(props: {
  projectState: ProjectStateResponse;
  commits: EditorCommits;
  /** The photos have no valid places, so there is nothing to choose from. */
  disabled: boolean;
}) {
  const tr = useTr();
  const { commits, disabled } = props;
  const { project } = props.projectState;
  const { photometric, editor, seam_constraints: marks } = project;
  const size = useSeamState((state) => state.size);
  const { usual, largest } = spotSizes(project);
  const on = photometric.seam === "on";
  const best = on && photometric.seam_mode === "graphcut";
  const set = (settings: Partial<typeof photometric>) =>
    void commits.run("project_set_photometric", { settings: { ...photometric, ...settings } });

  return (
    <>
      <section className="pw-sec">
        <h2>{tr("Seams")}</h2>
        {disabled ? (
          <p>
            {tr("Line up the photos first. Then you can choose which photo a spot is taken from.")}
          </p>
        ) : best ? (
          <>
            <p>
              {tr(
                "The white lines show where one photo ends and the next begins. Click a person or thing to take it from another photo, or paint over a larger area.",
              )}
            </p>
            <LiveSlider
              label={tr("Size of the spot")}
              unit=" px"
              value={Math.min(largest, size ?? usual)}
              min={10}
              max={largest}
              step={2}
              onLive={(next) => useSeamState.getState().setLiveSize(next)}
              onCommit={(next) => useSeamState.getState().setSize(next)}
            />
          </>
        ) : (
          <TurnOnSeams project={project} commits={commits} primary />
        )}
      </section>
      <section className="pw-sec">
        <h2>
          {tr("Your changes")}
          {marks ? (
            <button
              type="button"
              className="pw-link"
              onClick={() => void commits.run("seam_constraint_clear", {})}
            >
              {tr("Remove all")}
            </button>
          ) : null}
        </h2>
        <p>
          {!marks
            ? tr("None. The seams were placed automatically.")
            : best
              ? tr("The outlined places show the photos you chose.")
              : tr("Your choices are kept, but they have no effect without the best seams.")}
        </p>
        {constraintCanvasIsStale(marks, editor.output_width, editor.output_height) &&
        !sameShape(marks!, editor) ? (
          <p>
            {tr(
              "The projection has changed since you chose these places. Check that they still fit.",
            )}
          </p>
        ) : null}
      </section>
      <section className="pw-sec">
        <h2>{tr("Between the photos")}</h2>
        <Segmented
          label={tr("Between the photos")}
          className="pw-wide"
          choices={[
            {
              value: "seams",
              label: tr("Best seams"),
              title: tr("The program looks for the lines where a change of photo shows least"),
            },
            {
              value: "mixed",
              label: tr("No seams"),
              title: tr("Where photos overlap they are mixed; moving things may look double"),
            },
          ]}
          value={best ? "seams" : on ? null : "mixed"}
          onChange={(next) =>
            set(next === "seams" ? { seam: "on", seam_mode: "graphcut" } : { seam: "off" })
          }
        />
        <label className="pw-tickbox">
          <input
            type="checkbox"
            checked={photometric.seam_align === true}
            disabled={!on}
            onChange={(event) => set({ seam_align: event.currentTarget.checked })}
          />
          <span>{tr("Line up edges along the seams")}</span>
        </label>
      </section>
    </>
  );
}

/** A smaller raster of the same shape is only a coarser one. */
function sameShape(
  marks: { canvas_width: number; canvas_height: number },
  editor: { output_width: number; output_height: number },
): boolean {
  const height = (marks.canvas_width * editor.output_height) / editor.output_width;
  return marks.canvas_width <= editor.output_width && Math.abs(height - marks.canvas_height) <= 1;
}
