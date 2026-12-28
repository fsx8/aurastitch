import type { PhotometricSettingsV1 } from "../../../../app/types";
import { useTr } from "../../../../i18n";
import { LiveSlider } from "../../controls/LiveSlider";
import { Choice, More, Tick } from "../fields";

type Raw = NonNullable<PhotometricSettingsV1["raw_preprocess"]>;

const START: Required<Raw> = {
  noise_reduction: false,
  ca_removal: false,
  noise_reduction_strength: "Legacy",
  ca_mode: "LegacyFixed",
  ca_manual_scales: { r: 0, b: 0 },
  highlight_recovery: false,
};
/** What the fixed correction does; the manual one starts there. */
const FIXED = { r: 0.0005, b: -0.0005 };

/** Noise: one list for the old switch and the newer strengths. */
type Noise = "none" | "median" | "Low" | "Medium" | "High";
type Fringes = "none" | "fixed" | "Adaptive" | "Manual";

/** How RAW files are developed (ADR-0013). */
export function RawSection(props: {
  photometric: PhotometricSettingsV1;
  set: (settings: Partial<PhotometricSettingsV1>) => void;
}) {
  const tr = useTr();
  const raw: Required<Raw> = { ...START, ...props.photometric.raw_preprocess };
  const set = (change: Partial<Raw>) => props.set({ raw_preprocess: { ...raw, ...change } });
  const { noise_reduction_strength: strength, ca_mode: mode } = raw;
  const noise: Noise =
    strength === "Legacy"
      ? raw.noise_reduction
        ? "median"
        : "none"
      : strength === "Off"
        ? "none"
        : strength;
  const fringes: Fringes = mode === "LegacyFixed" ? (raw.ca_removal ? "fixed" : "none") : mode;
  const scales = raw.ca_manual_scales;

  return (
    <section className="pw-sec">
      <More label={tr("RAW files")} open={noise !== "none" || fringes !== "none"}>
        <Choice
          label={tr("Noise")}
          value={noise}
          options={[
            ["none", tr("Leave")],
            ["median", tr("Median filter")],
            ["Low", tr("Reduce a little")],
            ["Medium", tr("Reduce")],
            ["High", tr("Reduce strongly")],
          ]}
          onChange={(next) =>
            set(
              next === "none" || next === "median"
                ? { noise_reduction_strength: "Legacy", noise_reduction: next === "median" }
                : { noise_reduction_strength: next },
            )
          }
        />
        <Choice
          label={tr("Colour fringes")}
          title={tr("Red and blue edges at high contrasts (chromatic aberration)")}
          value={fringes}
          options={[
            ["none", tr("Leave")],
            ["Adaptive", tr("Remove")],
            ["fixed", tr("Remove, fixed amount")],
            ["Manual", tr("By hand")],
          ]}
          onChange={(next) => {
            if (next === "none" || next === "fixed") {
              set({ ca_mode: "LegacyFixed", ca_removal: next === "fixed" });
            } else {
              const empty = scales.r === 0 && scales.b === 0;
              set({
                ca_mode: next,
                ...(next === "Manual" && empty ? { ca_manual_scales: FIXED } : {}),
              });
            }
          }}
        />
        {fringes === "Manual"
          ? (["r", "b"] as const).map((channel) => (
              <LiveSlider
                key={channel}
                label={channel === "r" ? tr("Size of red") : tr("Size of blue")}
                unit=" %"
                value={scales[channel]}
                min={-0.003}
                max={0.003}
                numberMin={-0.05}
                numberMax={0.05}
                step={0.0001}
                scale={100}
                onLive={() => {}}
                onCommit={(value) => set({ ca_manual_scales: { ...scales, [channel]: value } })}
              />
            ))
          : null}
        <Tick
          label={tr("Recover blown-out areas")}
          checked={raw.highlight_recovery}
          onChange={(highlight_recovery) => set({ highlight_recovery })}
        />
      </More>
    </section>
  );
}
