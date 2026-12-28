/** The settings of "Blending". Where the seams run is in the Seams mode. */

import type { PhotometricSettingsV1 } from "../../../../app/types";
import { useTr } from "../../../../i18n";
import {
  clampFusionSigma,
  DEFAULT_EXPOSURE_FUSION_SIGMA,
} from "../../../panels/exposure/photometric/utils";
import { LiveSlider } from "../../controls/LiveSlider";
import { Choice, More, Tick } from "../fields";
import { GroupHeader } from "../GroupHeader";
import type { GroupProps } from "../groupProps";

export function BlendingColumn(props: GroupProps) {
  const tr = useTr();
  const { commits, defaults } = props;
  const { project } = props.projectState;
  const { photometric } = project;
  const set = (settings: Partial<PhotometricSettingsV1>) =>
    void commits.run("project_set_photometric", { settings: { ...photometric, ...settings } });

  const { blend } = photometric;
  const automatic = photometric.exposure_fusion_auto !== false;
  const fusion = photometric.exposure_fusion ? "on" : automatic ? "auto" : "off";
  const seams = photometric.seam === "on";
  const placed =
    photometric.seam_priority_weight !== 1 ||
    Math.abs(photometric.seam_smoothness_weight - 0.1) > 1e-6;

  return (
    <>
      <GroupHeader
        group="blending"
        project={project}
        defaults={defaults}
        commits={commits}
        automatic={tr("The photos run softly into each other, and moving things appear once.")}
      />
      <section className="pw-sec">
        <h2>{tr("Transition")}</h2>
        <Choice
          label={tr("Method")}
          value={blend}
          options={[
            ["multiband", tr("Best for most")],
            ["feather", tr("Simple fade")],
            ["gradient", tr("Even out colours")],
            ...(["multiband", "feather", "gradient"].includes(blend)
              ? []
              : [[blend, blend] as [string, string]]),
          ]}
          title={tr("Exact names: Multiband, Feather, Gradient")}
          onChange={(next) => set({ blend: next })}
        />
        {blend === "gradient" ? (
          <p>{tr("Works for files with 8 bits per colour, such as JPEG.")}</p>
        ) : null}
      </section>
      <section className="pw-sec">
        <h2>{tr("Along the seams")}</h2>
        <Tick
          label={tr("Even out brightness along the seams")}
          title={tr("Takes away steps in brightness that show in smooth places, such as the sky.")}
          checked={photometric.seam_level === true}
          disabled={!seams}
          onChange={(seam_level) => set({ seam_level })}
        />
        <Tick
          label={tr("Line up edges along the seams")}
          title={tr("Bends photos a little where lines do not meet at a seam.")}
          checked={photometric.seam_align === true}
          disabled={!seams}
          onChange={(seam_align) => set({ seam_align })}
        />
      </section>
      <section className="pw-sec">
        <h2>{tr("Moving things")}</h2>
        <Choice
          label={tr("People, cars, waves")}
          stacked
          value={photometric.deghost ?? "off"}
          options={[
            ["auto", tr("Remove double ones automatically")],
            ["on", tr("Always look for double ones")],
            ["off", tr("Leave as they are")],
          ]}
          onChange={(deghost) => set({ deghost })}
        />
        <p>{tr("To choose the photo for a spot yourself, use Seams.")}</p>
      </section>
      <section className="pw-sec">
        <h2>{tr("Mixed exposures")}</h2>
        <Choice
          stacked
          label={tr("Use the best exposed parts")}
          title={tr("Exposure fusion")}
          value={fusion}
          options={[
            ["auto", tr("When the contrast is high")],
            ["on", tr("Always")],
            ["off", tr("Never")],
          ]}
          onChange={(next) =>
            set({ exposure_fusion: next === "on", exposure_fusion_auto: next !== "off" })
          }
        />
        {fusion === "off" ? null : (
          <LiveSlider
            label={tr("Softness of the mix")}
            unit=""
            value={photometric.exposure_fusion_sigma ?? DEFAULT_EXPOSURE_FUSION_SIGMA}
            min={0.05}
            max={1}
            numberMin={0.01}
            step={0.01}
            onLive={() => {}}
            onCommit={(value) => set({ exposure_fusion_sigma: clampFusionSigma(value) })}
          />
        )}
        {fusion === "on" ? (
          <Tick
            label={tr("Also bring out more from single photos")}
            title={tr("Mixes each photo with a darker and a brighter copy of itself.")}
            checked={photometric.exposure_fusion_single === true}
            onChange={(exposure_fusion_single) => set({ exposure_fusion_single })}
          />
        ) : null}
      </section>
      <section className="pw-sec">
        <More open={photometric.zero_overlap || placed}>
          <Tick
            label={tr("Hard cut at the seams")}
            title={tr("No transition at all (zero overlap)")}
            checked={photometric.zero_overlap}
            onChange={(zero_overlap) => set({ zero_overlap })}
          />
          <LiveSlider
            label={tr("Prefer the middle of a photo")}
            unit=" %"
            value={photometric.seam_priority_weight}
            min={0}
            max={4}
            numberMax={100}
            step={0.05}
            scale={100}
            disabled={!seams}
            onLive={() => {}}
            onCommit={(seam_priority_weight) => set({ seam_priority_weight })}
          />
          <LiveSlider
            label={tr("Prefer short seams")}
            unit=" %"
            value={photometric.seam_smoothness_weight}
            min={0}
            max={1}
            numberMax={100}
            step={0.01}
            scale={100}
            disabled={!seams}
            onLive={() => {}}
            onCommit={(seam_smoothness_weight) => set({ seam_smoothness_weight })}
          />
        </More>
      </section>
    </>
  );
}
