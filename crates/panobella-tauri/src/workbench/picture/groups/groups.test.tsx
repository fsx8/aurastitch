/** What the controls of the deeper groups send to the backend: the same
 * commands and values as the old panels. */

import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vite-plus/test";
import { AppStoreProvider } from "../../../app/store";
import type { PanobellaProjectV1, ProjectStateResponse } from "../../../app/types";
import { DialogsProvider } from "../../../components/dialogs/useDialogs";
import { I18nProvider } from "../../../i18n";
import { newProjectSettings } from "../../../profile/pictureSettings";
import { makeState } from "../../../test/appTestHarness";
import { defaultOptimizeDraft } from "../../panels/exposure/photometric/utils";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { LiveTone } from "../stage/liveTone";
import { alignmentStatus } from "../status/alignmentStatus";
import type { SettingsGroup } from "./changed";
import { GroupColumn } from "./GroupColumn";
import { ranges } from "./lens/LensColumn";

vi.mock("../../../runtime", async (original) => ({
  ...(await original<Record<string, unknown>>()),
  appInvoke: vi.fn(async () => {
    throw new Error("not here");
  }),
}));

function show(group: SettingsGroup, change: Partial<PanobellaProjectV1> = {}) {
  const state: ProjectStateResponse = makeState(
    ["/a.jpg", "/b.jpg", "/c.jpg"].map((path) => ({ path, enabled: true })),
  );
  const { project } = state;
  const fresh = { ...project, ...newProjectSettings(project) };
  fresh.images = project.images.map((image, id) => ({ ...image, id, lens_group_id: "lens-1" }));
  state.project = { ...fresh, ...change };
  const run = vi.fn<EditorCommits["run"]>(async () => null);
  const batch = vi.fn<EditorCommits["batch"]>(async () => null);
  const onAlign = vi.fn();
  const onAlignFresh = vi.fn();
  const tone = new LiveTone();
  const shown = vi.spyOn(tone, "show");
  render(
    <I18nProvider>
      <AppStoreProvider>
        <DialogsProvider>
          <GroupColumn
            group={group}
            projectState={state}
            defaults={fresh}
            status={{ ...alignmentStatus(state), included: 3, current: true }}
            commits={{ run, batch } as unknown as EditorCommits}
            tone={tone}
            onAlign={onAlign}
            onAlignFresh={onAlignFresh}
          />
        </DialogsProvider>
      </AppStoreProvider>
    </I18nProvider>,
  );
  const choose = (label: string, value: string) =>
    fireEvent.change(screen.getByLabelText(label, { selector: "select" }), { target: { value } });
  const tick = (label: string) => fireEvent.click(screen.getByLabelText(label));
  const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
  return { run, batch, shown, onAlign, onAlignFresh, choose, tick, press, project: state.project };
}

const optimize = defaultOptimizeDraft();

describe("Colour and tone", () => {
  it("sends every choice as the whole photometric section", () => {
    const { run, choose, tick, project } = show("colour");
    const last = (settings: object) =>
      expect(run).toHaveBeenLastCalledWith("project_set_photometric", {
        settings: { ...project.photometric, ...settings },
      });
    fireEvent.click(screen.getByRole("radio", { name: "By temperature" }));
    last({ wb_kelvin: 5500, wb_tint: 0 });
    choose("Brightness", "strong");
    last({ exposure_comp: "strong" });
    tick("Match the colours too");
    last({ exposure_mode: "rgb" });
    choose("Match to", "1");
    last({ exposure_reference_id: 1 });
    tick("Photo 2");
    last({ excluded_images: [1] });
    choose("Series", "merge_to_hdr");
    last({ hdr_workflow: "merge_to_hdr", hdr_merge_using: null });
    const raw = {
      noise_reduction: false,
      ca_removal: false,
      noise_reduction_strength: "Legacy",
      ca_mode: "LegacyFixed",
      ca_manual_scales: { r: 0, b: 0 },
      highlight_recovery: false,
    };
    choose("Noise", "median");
    last({ raw_preprocess: { ...raw, noise_reduction: true } });
    choose("Noise", "High");
    last({ raw_preprocess: { ...raw, noise_reduction_strength: "High" } });
    choose("Colour fringes", "fixed");
    last({ raw_preprocess: { ...raw, ca_removal: true } });
    choose("Colour fringes", "Manual");
    last({
      raw_preprocess: { ...raw, ca_mode: "Manual", ca_manual_scales: { r: 0.0005, b: -0.0005 } },
    });
    tick("Recover blown-out areas");
    last({ raw_preprocess: { ...raw, highlight_recovery: true } });
  });

  it("evens out dark corners in the solve section", () => {
    const { run, choose } = show("colour");
    choose("Dark corners", "auto");
    expect(run).toHaveBeenLastCalledWith("project_set_optimize", {
      settings: { ...optimize, vignetting: "auto" },
    });
  });

  it("shows the tone curve only for HDR, live while it is dragged", () => {
    const { run, shown, project } = show("colour", {
      photometric: {
        ...(newProjectSettings(makeState([]).project)
          .photometric as PanobellaProjectV1["photometric"]),
        hdr_workflow: "merge_to_hdr",
      },
    });
    const contrast = screen.getByRole("slider", { name: "Contrast" });
    fireEvent.pointerDown(contrast, { button: 0 });
    fireEvent.input(contrast, { target: { value: "1.5" } });
    expect(shown).toHaveBeenLastCalledWith(
      expect.objectContaining({ tonemap: expect.objectContaining({ contrast: 1.5 }) }),
    );
    expect(run).not.toHaveBeenCalled();
    fireEvent(contrast, new Event("change"));
    expect(run).toHaveBeenCalledTimes(1);
    expect(run).toHaveBeenCalledWith("project_set_photometric", {
      settings: {
        ...project.photometric,
        tonemap: {
          exposure: 0,
          contrast: 1.5,
          saturation: 1,
          gamma: 2.2,
          operator: "classic",
          white_point: 4,
        },
      },
    });
  });
});

describe("Blending", () => {
  it("sends every choice as the whole photometric section", () => {
    const { run, choose, tick, project } = show("blending");
    const last = (settings: object) =>
      expect(run).toHaveBeenLastCalledWith("project_set_photometric", {
        settings: { ...project.photometric, ...settings },
      });
    choose("Method", "gradient");
    last({ blend: "gradient" });
    choose("People, cars, waves", "off");
    last({ deghost: "off" });
    choose("Use the best exposed parts", "on");
    last({ exposure_fusion: true, exposure_fusion_auto: true });
    choose("Use the best exposed parts", "off");
    last({ exposure_fusion: false, exposure_fusion_auto: false });
    tick("Hard cut at the seams");
    last({ zero_overlap: true });
  });

  it("names what was changed and takes it back in one step", () => {
    const fresh = newProjectSettings(makeState([]).project).photometric!;
    const { batch, press } = show("blending", {
      photometric: { ...fresh, blend: "feather", feather_radius: 9 } as typeof fresh,
    });
    expect(screen.getByText("Transition, Softness of the transition")).toBeTruthy();
    press("Back to automatic");
    expect(batch).toHaveBeenCalledTimes(1);
    expect(batch).toHaveBeenCalledWith([
      ["project_set_photometric", { settings: { ...fresh, feather_radius: null } }],
    ]);
  });
});

describe("Alignment", () => {
  it("sends every choice", () => {
    const { run, batch, onAlign, onAlignFresh, choose, tick, press, project } = show("alignment");
    const last = (settings: object) =>
      expect(run).toHaveBeenLastCalledWith("project_set_optimize", {
        settings: { ...optimize, ...settings },
      });
    choose("Lens distortion", "heavy_shift");
    last({ optimize_distortion: true, optimize_principal_point: true, optimize_shift: true });
    tick("Always work out the focal length");
    last({ optimize_lens: true, self_calib: "focal" });
    tick("Move the photos");
    last({ optimize_poses: false });
    choose("Fixed photo", "2");
    last({ fixed_images: [2] });
    tick("Photo 1");
    last({ excluded_images: [0] });
    tick("Level by the lines I set");
    last({ level_second_pass: true });
    choose("Level by", "off");
    expect(batch).toHaveBeenLastCalledWith([
      ["project_set_metadata_placement_auto_level", { enabled: false }],
    ]);
    choose("Level by", "sensors");
    expect(batch).toHaveBeenLastCalledWith([
      ["project_set_metadata_placement_auto_level", { enabled: true }],
      ["project_set_metadata_placement_level_from_lines", { enabled: false }],
    ]);
    choose("Photos are already roughly in place", "on");
    expect(run).toHaveBeenLastCalledWith("project_set_metadata_placement_already_positioned_mode", {
      mode: "on",
    });
    choose("The camera", "planar_mosaic");
    expect(run).toHaveBeenLastCalledWith("project_set_stitch_mode", {
      stitch_mode: "planar_mosaic",
    });
    press("Align again");
    expect(onAlign).toHaveBeenCalledTimes(1);
    press("Align everything anew");
    expect(onAlignFresh).toHaveBeenCalledTimes(1);
    expect(project.optimize).toBeNull();
  });

  it("sets the place of single photos only with photos from another place", () => {
    const { run, choose } = show("alignment", {
      optimize: { ...optimize, optimize_viewpoint: true },
    });
    choose("Photo 2", "keep");
    expect(run).toHaveBeenLastCalledWith("project_set_optimize", {
      settings: { ...optimize, optimize_viewpoint: true, viewpoint_modes: { 1: "keep" } },
    });
  });
});

describe("Lens and camera", () => {
  it("sends every choice", () => {
    const { run, choose } = show("lens");
    choose("Type", "circular");
    expect(run).toHaveBeenLastCalledWith("project_lens_group_set_model", {
      lens_group_id: "lens-1",
      model: "fisheye-equidistant",
      circle_format: "circular",
      fov_deg: 180,
    });
    choose("Camera curve", "linear");
    expect(run).toHaveBeenLastCalledWith("project_set_lens_group_response_curve", {
      lens_group_id: "lens-1",
      selection_mode: "linear",
      asset_id: null,
    });
    choose("Another one for", "2");
    choose("Its curve", "linear");
    expect(run).toHaveBeenLastCalledWith("project_set_image_response_curve", {
      image_id: 2,
      selection_mode: "linear",
      asset_id: null,
    });
    choose("Colour fringes", "estimate");
    expect(run).toHaveBeenLastCalledWith("project_set_optimize", {
      settings: { ...optimize, ca: "estimate" },
    });
  });

  it("names the photos of a lens shortly", () => {
    expect(ranges([1, 2, 3, 5, 7, 8])).toBe("1-3, 5, 7-8");
    expect(ranges([])).toBe("");
  });
});
