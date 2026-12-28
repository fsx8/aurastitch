/** The settings of "Lens and camera", for one group of photos with the same
 * lens at a time. */

import React from "react";
import { useAppStore } from "../../../../app/store";
import type { LensGroupV1, ProjectOptimizeV1 } from "../../../../app/types";
import { Modal } from "../../../../components/dialogs/Modal";
import { useI18n, useTr } from "../../../../i18n";
import { defaultOptimizeDraft } from "../../../panels/exposure/photometric/utils";
import { LensProfileList } from "../../../panels/lensSettings/LensProfileList";
import { LensToolDialogs, LensTools } from "../../../panels/lensSettings/LensTools";
import { useLensTools, useReferenceImageSize } from "../../../panels/lensSettings/useLensTools";
import { groupValues, lensGeometry } from "../../../panels/lensSettings/values";
import { Choice, Fact, More } from "../fields";
import { GroupHeader } from "../GroupHeader";
import type { GroupProps } from "../groupProps";
import { CameraCurve } from "./CameraCurve";

type LensType = "rectilinear" | "circular" | "fullframe";

export function LensColumn(props: GroupProps) {
  const tr = useTr();
  const { locale } = useI18n();
  const { commits, defaults, projectState } = props;
  const { project } = projectState;
  const lenses = project.lens_groups;
  const setLensDatabaseOpen = useAppStore((state) => state.setLensDatabaseOpen);
  const setCameraDatabaseOpen = useAppStore((state) => state.setCameraDatabaseOpen);
  const [chosen, setChosen] = React.useState<string | null>(null);
  const [profileId, setProfileId] = React.useState<string | null>(null);
  const [manager, setManager] = React.useState(false);
  const lens = lenses.find(({ id }) => id === chosen) ?? lenses[0] ?? null;
  const tools = useLensTools({
    project,
    groupId: lens?.id ?? null,
    selectedProfileId: profileId,
    onSelectProfile: setProfileId,
  });
  const optimize: ProjectOptimizeV1 = project.optimize ?? defaultOptimizeDraft();

  const values = groupValues(project, lens?.id ?? null);
  const size = useReferenceImageSize(tools.referencePath);
  const { crop, hfov, shiftLong, shiftShort } = lensGeometry(values, size);
  const exif = tools.referenceImage?.exif ?? null;
  const number = (value: number | null | undefined, digits: number, unit: string) =>
    value == null || !Number.isFinite(value)
      ? tr("Not known")
      : `${value.toLocaleString(locale === "pseudo" ? "en" : locale, {
          maximumFractionDigits: digits,
        })}${unit}`;

  const setType = (type: LensType) => {
    if (!lens) return;
    const fov = lens.params?.fisheye?.fov_deg;
    const known = typeof fov === "number" && fov > 1 && fov < 359;
    void commits.run("project_lens_group_set_model", {
      lens_group_id: lens.id,
      model: type === "rectilinear" ? "pinhole-radtan" : "fisheye-equidistant",
      circle_format: type === "fullframe" ? "fullframe" : "circular",
      fov_deg: type !== "rectilinear" && known ? fov : 180,
    });
  };

  const bound = lens ? (project.lens_profile_bindings?.[lens.id]?.profile_id ?? "") : "";
  const profiles = project.lens_profiles ?? [];

  return (
    <>
      <GroupHeader
        group="lens"
        project={project}
        defaults={defaults}
        commits={commits}
        automatic={tr("Lens and camera are read from the photos.")}
      />
      <section className="pw-sec">
        <h2>{tr("Lens")}</h2>
        {lenses.length > 1 ? (
          <Choice
            label={tr("Photos")}
            value={lens?.id ?? ""}
            options={lenses.map(({ id }, index) => [
              id,
              tr("Lens {number}: {photos}", {
                number: index + 1,
                photos: ranges(
                  project.images.flatMap((photo, at) =>
                    photo.lens_group_id === id ? [at + 1] : [],
                  ),
                ),
              }),
            ])}
            onChange={setChosen}
          />
        ) : null}
        <Choice<LensType>
          label={tr("Type")}
          title={tr("Exact names: Rectilinear, Circular fisheye, Full-frame fisheye")}
          value={typeOf(lens)}
          options={[
            ["rectilinear", tr("Normal")],
            ["fullframe", tr("Fisheye, fills the photo")],
            ["circular", tr("Fisheye, round image")],
          ]}
          disabled={!lens}
          onChange={setType}
        />
        <Fact label={tr("Lens")} value={exif?.lens_model || tr("Not known")} />
        <Fact
          label={tr("Camera")}
          value={cameraName(exif?.make_name, exif?.model_name) || tr("Not known")}
        />
        <Fact label={tr("Focal length")} value={number(values.focalMm, 1, " mm")} />
        <Fact label={tr("Angle of view, across")} value={number(hfov, 1, "°")} />
        <Fact
          label={tr("Crop factor")}
          title={tr("How much smaller the sensor is than 35 mm film")}
          value={number(crop, 2, "")}
        />
        <button
          type="button"
          className="pw-btn"
          disabled={!tools.referenceImage}
          onClick={() => tools.setExplainImageId(tools.referenceImage?.id ?? null)}
        >
          {tr("Correct these details…")}
        </button>
      </section>
      <section className="pw-sec">
        <h2>{tr("Corrections")}</h2>
        <Choice
          label={tr("Profile")}
          title={tr("Measured values of a lens, kept in the project")}
          value={bound}
          options={[
            ...(bound ? [] : [["", tr("None")] as [string, string]]),
            ...profiles.map(({ id, name }): [string, string] => [id, name ?? id]),
          ]}
          disabled={!lens || profiles.length === 0}
          onChange={(id) => {
            if (!lens || !id) return;
            void commits.run("project_lens_profile_apply_to_lens_group", {
              lens_group_id: lens.id,
              profile_id: id,
              locked: false,
              intrinsics: true,
              locks_priors: true,
              photometric: true,
            });
          }}
        />
        <Choice
          label={tr("Colour fringes")}
          title={tr("Red and blue edges at high contrasts (chromatic aberration)")}
          value={optimize.ca}
          options={[
            ["off", tr("Leave")],
            ["estimate", tr("Measure and correct")],
            ["on", tr("By the lens profile")],
          ]}
          onChange={(ca) =>
            void commits.run("project_set_optimize", { settings: { ...optimize, ca } })
          }
        />
        <button type="button" className="pw-btn" onClick={() => setManager(true)}>
          {tr("Profiles and measuring…")}
        </button>
      </section>
      <section className="pw-sec">
        <More open={curveChosen(project)}>
          <CameraCurve project={project} lens={lens} commits={commits} />
          <Fact
            label={tr("Distortion")}
            title="k1 · k2 · k3"
            value={
              [values.k1, values.k2, values.k3].some((value) => value !== null)
                ? [values.k1, values.k2, values.k3].map((k) => number(k ?? 0, 3, "")).join(" · ")
                : tr("Not known")
            }
          />
          <Fact
            label={tr("Lens shift")}
            title={tr("Long side · short side")}
            value={
              shiftLong === null || shiftShort === null
                ? tr("Not known")
                : `${number(shiftLong, 2, " %")} · ${number(shiftShort, 2, " %")}`
            }
          />
          <div className="pw-pair">
            <button type="button" className="pw-btn" onClick={() => setLensDatabaseOpen(true)}>
              {tr("All lenses…")}
            </button>
            <button type="button" className="pw-btn" onClick={() => setCameraDatabaseOpen(true)}>
              {tr("All cameras…")}
            </button>
          </div>
        </More>
      </section>

      <Modal
        open={manager}
        title={tr("Lens profiles and measuring")}
        width="min(920px, 100%)"
        onClose={() => setManager(false)}
      >
        <div className="pw-dialog">
          <LensProfileList
            profiles={profiles}
            selectedId={profileId}
            onSelect={setProfileId}
            tools={tools}
          />
          <LensTools tools={tools} />
        </div>
      </Modal>
      <LensToolDialogs project={project} tools={tools} />
    </>
  );
}

function curveChosen(project: GroupProps["projectState"]["project"]): boolean {
  return [project.lens_group_response_curves, project.image_response_curves].some((choices) =>
    Object.values(choices ?? {}).some((choice) => choice !== "auto"),
  );
}

function typeOf(lens: LensGroupV1 | null): LensType {
  if (lens?.kind !== "FisheyeEquidistant") return "rectilinear";
  return lens.params?.fisheye?.format === "Fullframe" ? "fullframe" : "circular";
}

/** Many models already start with the maker's name. */
function cameraName(make?: string | null, model?: string | null): string {
  if (!make || !model) return model || make || "";
  const [first] = make.split(" ");
  return model.toLowerCase().startsWith(first.toLowerCase()) ? model : `${make} ${model}`;
}

/** 1, 2, 3, 5 is "1-3, 5". */
export function ranges(numbers: number[]): string {
  const parts: string[] = [];
  for (let at = 0; at < numbers.length;) {
    let end = at;
    while (numbers[end + 1] === numbers[end] + 1) end += 1;
    parts.push(end > at ? `${numbers[at]}-${numbers[end]}` : String(numbers[at]));
    at = end + 1;
  }
  return parts.join(", ");
}
