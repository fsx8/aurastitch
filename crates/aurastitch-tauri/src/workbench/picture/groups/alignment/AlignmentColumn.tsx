/** The settings of "Alignment": how well the photos fit, and what is worked
 * out about them. */

import React from "react";
import type { ProjectOptimizeV1, StitchMode } from "../../../../app/types";
import type { ImageViewpointMode, PlanarTransformModel } from "../../../../app/types/editor";
import type { MetadataPlacementModeV1 } from "../../../../app/types/metadata";
import { Modal } from "../../../../components/dialogs/Modal";
import { useI18n, useTr } from "../../../../i18n";
import { defaultOptimizeDraft } from "../../../panels/exposure/photometric/utils";
import {
  applyDistortionPreset,
  distortionPreset,
  viewpointModeOf,
} from "../../../panels/OptimizerPanel";
import { RigStereoEditor } from "../../../panels/sourceImages/RigStereoEditor";
import { ParallaxEditor } from "../../../panoramaEditor/inspection/ParallaxEditor";
import { usesParallax } from "../changed";
import { Choice, Fact, More, PhotoTicks, Tick } from "../fields";
import { GroupHeader } from "../GroupHeader";
import type { GroupProps } from "../groupProps";

export function AlignmentColumn(props: GroupProps & { onAlignFresh: () => void }) {
  const tr = useTr();
  const { locale } = useI18n();
  const { commits, defaults, status, projectState } = props;
  const { project } = projectState;
  const photos = project.images;
  const optimize: ProjectOptimizeV1 = project.optimize ?? defaultOptimizeDraft();
  const placement = project.metadata_placement;
  const [dialog, setDialog] = React.useState<"rig" | "parallax" | null>(null);

  const set = (settings: Partial<ProjectOptimizeV1>) =>
    void commits.run("project_set_optimize", { settings: { ...optimize, ...settings } });
  const place = (part: string, args: Record<string, unknown>) =>
    void commits.run(`project_set_metadata_placement_${part}`, args);

  const numbered = photos.map(({ id }, index): [string, string] => [
    String(id),
    tr("Photo {number}", { number: index + 1 }),
  ]);
  const level =
    placement?.auto_level === false
      ? "off"
      : placement?.level_from_lines === false
        ? "sensors"
        : "auto";
  const planar = project.stitch_mode === "planar_mosaic";
  const held = new Set(optimize.excluded_images ?? []);
  const fixed = optimize.fixed_images[0];
  const solved = optimize.optimize_poses !== false;
  const parallax = usesParallax(project);
  const few = status.included < 2;

  return (
    <>
      <GroupHeader
        group="alignment"
        project={project}
        defaults={defaults}
        commits={commits}
        automatic={tr(
          "The photos are placed by what they have in common, and the horizon is level.",
        )}
      />

      <section className="pw-sec">
        <h2>{tr("Result")}</h2>
        <Fact
          label={tr("Photos in place")}
          value={tr("{count} of {total}", { count: status.placed, total: status.included })}
        />
        <Fact
          label={tr("Average deviation")}
          title={tr("How far the same point lies apart in two photos (reprojection error)")}
          value={
            status.errorPx === null
              ? tr("Not known")
              : `${status.errorPx.toLocaleString(locale === "pseudo" ? "en" : locale, {
                  maximumFractionDigits: 1,
                })} px`
          }
        />
        <button
          type="button"
          className={status.stale ? "pw-btn pw-primary" : "pw-btn"}
          disabled={few}
          onClick={props.onAlign}
        >
          {tr("Align again")}
        </button>
        <p className="pw-hint">
          {status.stale
            ? tr("Something changed since the photos were placed.")
            : tr("Uses the points there are, with the settings below.")}
        </p>
      </section>

      <section className="pw-sec">
        <h2>{tr("Horizon")}</h2>
        <Choice
          label={tr("Level by")}
          value={level}
          options={[
            ["auto", tr("Sensors, then picture")],
            ["sensors", tr("Sensors of the camera")],
            ["off", tr("Do not level")],
          ]}
          onChange={(next) =>
            void commits.batch([
              ["project_set_metadata_placement_auto_level", { enabled: next !== "off" }],
              ...(next === "off"
                ? []
                : [
                    [
                      "project_set_metadata_placement_level_from_lines",
                      { enabled: next === "auto" },
                    ] as [string, Record<string, unknown>],
                  ]),
            ])
          }
        />
        <Tick
          label={tr("Level by the lines I set")}
          title={tr("Horizontal and vertical lines from Points level the finished panorama.")}
          checked={optimize.level_second_pass === true}
          onChange={(level_second_pass) => set({ level_second_pass })}
        />
      </section>

      <section className="pw-sec">
        <h2>{tr("How it was photographed")}</h2>
        <Choice<StitchMode>
          stacked
          label={tr("The camera")}
          value={planar ? "planar_mosaic" : "panorama"}
          options={[
            ["panorama", tr("Turned on the spot")],
            ["planar_mosaic", tr("Moved along a flat surface")],
          ]}
          onChange={(stitch_mode) => void commits.run("project_set_stitch_mode", { stitch_mode })}
        />
        {planar ? (
          <>
            <Choice<PlanarTransformModel>
              stacked
              label={tr("How it was held")}
              value={project.planar.transform_model}
              options={[
                ["homography", tr("By hand, at any angle")],
                ["affine", tr("Straight at the surface")],
              ]}
              title={tr("Exact names: Homography, Affine")}
              onChange={(transform_model) =>
                void commits.run("project_set_planar_settings", {
                  settings: { ...project.planar, transform_model },
                })
              }
            />
            <Choice
              label={tr("Straight photo")}
              title={tr("The other photos are turned to match this one.")}
              value={String(project.planar.reference_image_id ?? "")}
              options={[["", tr("Automatic")], ...numbered]}
              onChange={(id) =>
                void commits.run("project_set_planar_settings", {
                  settings: {
                    ...project.planar,
                    reference_image_id: id === "" ? null : Number(id),
                  },
                })
              }
            />
            <button
              type="button"
              className="pw-btn"
              onClick={() => void commits.run("planar_fit_canvas_to_bounds")}
            >
              {tr("Fit the size to the photos")}
            </button>
          </>
        ) : null}
        <Tick
          label={tr("Some photos are from another place")}
          title={tr(
            "Works out where the camera stood; needs a flat subject (viewpoint correction).",
          )}
          checked={optimize.optimize_viewpoint}
          onChange={(optimize_viewpoint) => set({ optimize_viewpoint })}
        />
        {optimize.optimize_viewpoint ? (
          <Viewpoints photos={photos} optimize={optimize} set={set} />
        ) : null}
        {parallax ? (
          <button type="button" className="pw-btn" onClick={() => setDialog("parallax")}>
            {tr("Areas at their own distance…")}
          </button>
        ) : null}
        {project.rig || project.stereo?.enabled ? (
          <button type="button" className="pw-btn" onClick={() => setDialog("rig")}>
            {tr("Camera rig and stereo…")}
          </button>
        ) : null}
      </section>

      <section className="pw-sec">
        <h2>{tr("What is worked out")}</h2>
        <Choice
          label={tr("Lens distortion")}
          value={distortionPreset(optimize)}
          options={[
            ["none", tr("Automatic")],
            ["light", tr("Light")],
            ["heavy", tr("Heavy")],
            ["heavy_shift", tr("Heavy, lens shifted")],
          ]}
          onChange={(preset) => set(applyDistortionPreset(optimize, preset))}
        />
        <Tick
          label={tr("Always work out the focal length")}
          checked={optimize.optimize_lens}
          onChange={(on) => set({ optimize_lens: on, self_calib: on ? "focal" : "off" })}
        />
        <Tick
          label={tr("Move the photos")}
          title={tr("Off: every photo stays exactly where it is.")}
          checked={solved}
          onChange={(optimize_poses) => set({ optimize_poses })}
        />
      </section>

      <section className="pw-sec">
        <More
          open={
            fixed !== undefined ||
            held.size > 0 ||
            optimize.optimize_rolling_shutter ||
            placement?.enabled === false ||
            (placement?.already_positioned_mode ?? "auto") !== "auto"
          }
        >
          <Choice
            label={tr("Fixed photo")}
            title={tr("The other photos are placed around it.")}
            value={fixed === undefined ? "" : String(fixed)}
            options={[["", tr("None")], ...numbered]}
            disabled={!solved}
            onChange={(id) => set({ fixed_images: id === "" ? [] : [Number(id)] })}
          />
          <PhotoTicks
            label={tr("Photos that may move")}
            photos={photos}
            chosen={new Set(photos.flatMap(({ id }) => (held.has(id) ? [] : [id])))}
            disabled={() => !solved}
            onChange={(chosen) => {
              const out = photos.flatMap(({ id }) => (chosen.includes(id) ? [] : [id]));
              set({ excluded_images: out.length > 0 ? out : null });
            }}
          />
          <Tick
            label={tr("Start from the camera's sensors")}
            title={tr("Uses the direction that some cameras and drones store in their photos.")}
            checked={placement?.enabled !== false}
            onChange={(enabled) => place("project_enabled", { enabled })}
          />
          <Choice<MetadataPlacementModeV1>
            stacked
            label={tr("Photos are already roughly in place")}
            title={tr("Points are then only looked for where photos overlap.")}
            value={placement?.already_positioned_mode ?? "auto"}
            options={[
              ["auto", tr("Find out")],
              ["on", tr("Yes")],
              ["off", tr("No")],
            ]}
            onChange={(mode) => place("already_positioned_mode", { mode })}
          />
          <Tick
            label={tr("Correct rolling shutter")}
            title={tr("For photos taken while the camera moved")}
            checked={optimize.optimize_rolling_shutter}
            onChange={(optimize_rolling_shutter) => set({ optimize_rolling_shutter })}
          />
          <button
            type="button"
            className="pw-btn"
            disabled={few}
            title={tr("Finds all points again. Points you set yourself stay.")}
            onClick={props.onAlignFresh}
          >
            {tr("Align everything anew")}
          </button>
          {parallax ? null : (
            <button type="button" className="pw-btn" onClick={() => setDialog("parallax")}>
              {tr("Areas at their own distance…")}
            </button>
          )}
          {project.rig || project.stereo?.enabled ? null : (
            <button type="button" className="pw-btn" onClick={() => setDialog("rig")}>
              {tr("Camera rig and stereo…")}
            </button>
          )}
        </More>
      </section>

      <Modal
        open={dialog !== null}
        title={dialog === "rig" ? tr("Camera rig and stereo") : tr("Areas at their own distance")}
        width="min(920px, 100%)"
        onClose={() => setDialog(null)}
      >
        <div className="pw-dialog">
          {dialog === "rig" ? (
            <RigStereoEditor state={projectState} />
          ) : (
            <ParallaxEditor project={project} always />
          )}
        </div>
      </Modal>
    </>
  );
}

function Viewpoints(props: {
  photos: ReadonlyArray<{ id: number }>;
  optimize: ProjectOptimizeV1;
  set: (settings: Partial<ProjectOptimizeV1>) => void;
}) {
  const tr = useTr();
  const { optimize, set } = props;
  const change = (id: number, mode: ImageViewpointMode) => {
    const modes = { ...optimize.viewpoint_modes };
    if (mode === "optimize") delete modes[String(id)];
    else modes[String(id)] = mode;
    set({ viewpoint_modes: Object.keys(modes).length > 0 ? modes : null });
  };
  return (
    <div className="pw-many">
      {props.photos.map(({ id }, index) => (
        <Choice<ImageViewpointMode>
          key={id}
          label={tr("Photo {number}", { number: index + 1 })}
          value={viewpointModeOf(optimize, id)}
          options={[
            ["optimize", tr("Work out the place")],
            ["keep", tr("Keep the place")],
            ["reset", tr("Same place as the rest")],
          ]}
          onChange={(mode) => change(id, mode)}
        />
      ))}
    </div>
  );
}
