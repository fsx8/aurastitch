import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { AppStoreProvider, useAppStore } from "../../../../app/store";
import type { PhotometricSettingsV1, ProjectStateResponse } from "../../../../app/types";
import { I18nProvider } from "../../../../i18n";
import { PhotometricTabContainer } from "../PhotometricTabContainer";
import { RawPreprocessSection } from "./RawPreprocessSection";
import { SeamPlacementSection } from "./SeamPlacementSection";
import { HdrWorkflowSection } from "./sections";

vi.mock("../../../../app/runtime", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../../app/runtime")>();
  return {
    ...actual,
    appInvoke: vi.fn(),
  };
});

import { appInvoke } from "../../../../app/runtime";

const mockedInvoke = vi.mocked(appInvoke);

afterEach(() => {
  mockedInvoke.mockReset();
});

const TONEMAP_DRAFT: PhotometricSettingsV1 = {
  exposure_comp: "on",
  exposure_mode: "rgb",
  seam: "off",
  seam_mode: "simple",
  mask_behavior: "transparent",
  seam_priority_weight: 0,
  seam_smoothness_weight: 0,
  seam_levels: 1,
  blend: "feather",
  wb_kelvin: 6500,
  wb_tint: 0,
  zero_overlap: false,
  hdr_workflow: "merge_to_hdr",
  tonemap: { exposure: 0, contrast: 1, saturation: 1, gamma: 2.2 },
};

it("lets projects switch between seam ownership and continuous blending", () => {
  const setDraft = vi.fn();
  const settings = { ...TONEMAP_DRAFT, seam_mode: "graphcut" };
  render(<SeamPlacementSection draft={settings} setDraft={setDraft} />);
  const finder = screen.getByLabelText("Seam finder");
  expect(finder).toHaveValue("off");
  fireEvent.change(finder, { target: { value: "graphcut" } });
  expect(setDraft).toHaveBeenLastCalledWith({ ...settings, seam: "on" });
});

it("switches the alignment along seams, which needs seams", () => {
  const setDraft = vi.fn();
  const settings = { ...TONEMAP_DRAFT, seam: "on", seam_mode: "graphcut", seam_align: true };
  const { rerender } = render(<SeamPlacementSection draft={settings} setDraft={setDraft} />);
  const align = screen.getByLabelText("Align photos along seams");
  expect(align).toBeChecked();
  fireEvent.click(align);
  expect(setDraft).toHaveBeenLastCalledWith({ ...settings, seam_align: false });
  rerender(<SeamPlacementSection draft={{ ...settings, seam: "off" }} setDraft={setDraft} />);
  expect(align).toBeDisabled();
});

it("switches the leveling along seams, which needs seams", () => {
  const setDraft = vi.fn();
  const settings = { ...TONEMAP_DRAFT, seam: "on", seam_mode: "graphcut", seam_level: true };
  const { rerender } = render(<SeamPlacementSection draft={settings} setDraft={setDraft} />);
  const level = screen.getByLabelText("Even out brightness along seams");
  expect(level).toBeChecked();
  fireEvent.click(level);
  expect(setDraft).toHaveBeenLastCalledWith({ ...settings, seam_level: false });
  rerender(<SeamPlacementSection draft={{ ...settings, seam: "off" }} setDraft={setDraft} />);
  expect(level).toBeDisabled();
});

function SectionHarness(props: {
  draft: PhotometricSettingsV1;
  onDraft: (d: PhotometricSettingsV1) => void;
}) {
  const [draft, setDraft] = React.useState(props.draft);
  return (
    <I18nProvider>
      <HdrWorkflowSection
        draft={draft}
        setDraft={(value) => {
          const next = typeof value === "function" ? value(draft) : value;
          setDraft(next);
          props.onDraft(next);
        }}
        onAutoDetectBrackets={() => {}}
      />
    </I18nProvider>
  );
}

describe("HDR RAW motion rejection", () => {
  it("is off by default, is editable only in HDR merge mode, and survives mode changes", () => {
    const updates: PhotometricSettingsV1[] = [];
    render(
      <SectionHarness
        draft={{ ...TONEMAP_DRAFT, hdr_workflow: "none" }}
        onDraft={(d) => updates.push(d)}
      />,
    );
    expect(screen.queryByLabelText("Reduce motion in RAW brackets")).toBeNull();
    const mode = screen.getByLabelText("Mode");
    fireEvent.change(mode, { target: { value: "merge_to_hdr" } });
    const checkbox = screen.getByLabelText("Reduce motion in RAW brackets");
    expect(checkbox).not.toBeChecked();
    expect(checkbox).toHaveAccessibleDescription(
      /first image in each bracket as the reference instant/,
    );
    fireEvent.click(checkbox);
    expect(updates.at(-1)?.hdr_raw_motion_rejection).toBe(true);
    fireEvent.change(mode, { target: { value: "exposure_fusion" } });
    expect(screen.queryByLabelText("Reduce motion in RAW brackets")).toBeNull();
    fireEvent.change(mode, { target: { value: "merge_to_hdr" } });
    expect(screen.getByLabelText("Reduce motion in RAW brackets")).toBeChecked();
    fireEvent.click(screen.getByLabelText("Reduce motion in RAW brackets"));
    expect(updates.at(-1)?.hdr_raw_motion_rejection).toBe(false);
  });
});

describe("HdrWorkflowSection tone-mapper operator controls (ADR-0014)", () => {
  it("edits the operator and the extended_reinhard white point in the tonemap draft", () => {
    const updates: PhotometricSettingsV1[] = [];
    render(<SectionHarness draft={TONEMAP_DRAFT} onDraft={(d) => updates.push(d)} />);

    // The white-point field only exists for extended_reinhard.
    expect(screen.queryByLabelText("White point")).toBeNull();

    fireEvent.change(screen.getByLabelText("Tone mapper operator"), {
      target: { value: "extended_reinhard" },
    });
    const withOperator = updates.at(-1)!;
    expect(withOperator.tonemap?.operator).toBe("extended_reinhard");
    // Existing tonemap numbers survive the operator edit.
    expect(withOperator.tonemap?.gamma).toBe(2.2);

    // Changing the operator re-renders; the white-point input appears.
    const whitePoint = screen.getByLabelText("White point");
    expect(whitePoint).toHaveValue(4);
    expect(whitePoint).toHaveAttribute("min", "0.1");
    expect(whitePoint).toHaveAttribute("max", "100");

    fireEvent.change(whitePoint, { target: { value: "12.5" } });
    expect(updates.at(-1)!.tonemap?.white_point).toBe(12.5);
    // The operator selection persists alongside it.
    expect(updates.at(-1)!.tonemap?.operator).toBe("extended_reinhard");
  });

  it("keeps the white-point field hidden for the other operators", () => {
    const draft: PhotometricSettingsV1 = {
      ...TONEMAP_DRAFT,
      tonemap: { ...TONEMAP_DRAFT.tonemap!, operator: "filmic_hable" },
    };
    render(<SectionHarness draft={draft} onDraft={() => {}} />);
    expect((screen.getByLabelText("Tone mapper operator") as HTMLSelectElement).value).toBe(
      "filmic_hable",
    );
    expect(screen.queryByLabelText("White point")).toBeNull();
  });
});

describe("RawPreprocessSection strength/mode controls (ADR-0013)", () => {
  const RAW_DRAFT: PhotometricSettingsV1 = {
    ...TONEMAP_DRAFT,
    hdr_workflow: "none",
    raw_preprocess: { noise_reduction: true, ca_removal: true },
  };

  function RawHarness(props: {
    draft: PhotometricSettingsV1;
    onDraft: (d: PhotometricSettingsV1) => void;
  }) {
    const [draft, setDraft] = React.useState(props.draft);
    return (
      <I18nProvider>
        <RawPreprocessSection
          draft={draft}
          setDraft={(value) => {
            const next = typeof value === "function" ? value(draft) : value;
            setDraft(next);
            props.onDraft(next);
          }}
        />
      </I18nProvider>
    );
  }

  it("renders the legacy defaults: strength/mode dropdowns plus the governing checkboxes", () => {
    const updates: PhotometricSettingsV1[] = [];
    render(<RawHarness draft={RAW_DRAFT} onDraft={(d) => updates.push(d)} />);

    // Legacy strength first and selected: the legacy noise_reduction bool governs.
    const strength = screen.getByLabelText("Noise reduction strength") as HTMLSelectElement;
    expect(strength.value).toBe("Legacy");
    expect(screen.getByLabelText("Noise reduction")).toBeChecked();

    const caMode = screen.getByLabelText("Chromatic aberration mode") as HTMLSelectElement;
    expect(caMode.value).toBe("LegacyFixed");
    expect(screen.getByLabelText("CA removal")).toBeChecked();

    // Manual-only scale inputs and the opt-in highlight recovery are absent/off.
    expect(screen.queryByLabelText("Red scale offset")).toBeNull();
    expect(screen.queryByLabelText("Blue scale offset")).toBeNull();
    expect(screen.getByLabelText("Highlight recovery")).not.toBeChecked();
    expect(updates).toHaveLength(0);
  });

  it("switching the NR strength updates the draft and retires the legacy checkbox", () => {
    const updates: PhotometricSettingsV1[] = [];
    render(<RawHarness draft={RAW_DRAFT} onDraft={(d) => updates.push(d)} />);

    fireEvent.change(screen.getByLabelText("Noise reduction strength"), {
      target: { value: "Medium" },
    });

    const update = updates.at(-1)!;
    expect(update.raw_preprocess?.noise_reduction_strength).toBe("Medium");
    // The legacy bool and the other stored fields survive the edit.
    expect(update.raw_preprocess?.noise_reduction).toBe(true);
    expect(update.raw_preprocess?.ca_removal).toBe(true);
    // Explicit levels take precedence over the bool: the checkbox is retired.
    expect(screen.queryByLabelText("Noise reduction")).toBeNull();
  });

  it("Manual CA mode reveals the scale offsets seeded at the legacy fixed scales", () => {
    const updates: PhotometricSettingsV1[] = [];
    render(<RawHarness draft={RAW_DRAFT} onDraft={(d) => updates.push(d)} />);

    fireEvent.change(screen.getByLabelText("Chromatic aberration mode"), {
      target: { value: "Manual" },
    });

    const withMode = updates.at(-1)!;
    expect(withMode.raw_preprocess?.ca_mode).toBe("Manual");
    // Untouched scales seed at the legacy fixed offsets (+0.0005 / -0.0005),
    // not at the 0/0 serde default (a silent no-op).
    expect(withMode.raw_preprocess?.ca_manual_scales).toEqual({ r: 0.0005, b: -0.0005 });
    expect(screen.queryByLabelText("CA removal")).toBeNull();

    const red = screen.getByLabelText("Red scale offset");
    const blue = screen.getByLabelText("Blue scale offset");
    expect(red).toHaveValue(0.0005);
    expect(blue).toHaveValue(-0.0005);

    fireEvent.change(red, { target: { value: "0.0012" } });
    expect(updates.at(-1)!.raw_preprocess?.ca_manual_scales).toEqual({ r: 0.0012, b: -0.0005 });
  });

  it("explicitly stored manual scales are displayed verbatim, and Adaptive hides the inputs but keeps them", () => {
    const updates: PhotometricSettingsV1[] = [];
    const draft: PhotometricSettingsV1 = {
      ...RAW_DRAFT,
      raw_preprocess: {
        ...RAW_DRAFT.raw_preprocess!,
        ca_mode: "Manual",
        ca_manual_scales: { r: 0.004, b: -0.002 },
      },
    };
    const { unmount } = render(<RawHarness draft={draft} onDraft={(d) => updates.push(d)} />);
    expect(screen.getByLabelText("Red scale offset")).toHaveValue(0.004);
    expect(screen.getByLabelText("Blue scale offset")).toHaveValue(-0.002);
    unmount();

    render(<RawHarness draft={draft} onDraft={(d) => updates.push(d)} />);
    fireEvent.change(screen.getByLabelText("Chromatic aberration mode"), {
      target: { value: "Adaptive" },
    });
    const update = updates.at(-1)!;
    expect(update.raw_preprocess?.ca_mode).toBe("Adaptive");
    expect(update.raw_preprocess?.ca_manual_scales).toEqual({ r: 0.004, b: -0.002 });
    expect(screen.queryByLabelText("Red scale offset")).toBeNull();
  });

  it("toggles highlight recovery as an opt-in draft edit", () => {
    const updates: PhotometricSettingsV1[] = [];
    render(<RawHarness draft={RAW_DRAFT} onDraft={(d) => updates.push(d)} />);

    fireEvent.click(screen.getByLabelText("Highlight recovery"));
    expect(updates.at(-1)!.raw_preprocess?.highlight_recovery).toBe(true);
    // The strength/mode fields keep their legacy defaults (unchanged project state).
    expect(updates.at(-1)!.raw_preprocess?.noise_reduction_strength).toBe("Legacy");
    expect(updates.at(-1)!.raw_preprocess?.ca_mode).toBe("LegacyFixed");
  });
});

describe("PhotometricTabContainer RAW preprocess persistence (ADR-0013)", () => {
  it("routes RAW preprocess edits through project_set_photometric", async () => {
    const projectState = {
      project_path: "/tmp/raw-demo.aurastitch.json",
      dirty: false,
      project: {
        version: 1,
        stitch_mode: "panorama",
        images: [{ id: 0, image: { path: "/abs/a.jpg" }, enabled: true }],
        lens_groups: [],
        optimize: null,
        photometric: {
          ...TONEMAP_DRAFT,
          hdr_workflow: "none" as const,
          raw_preprocess: { noise_reduction: false, ca_removal: false },
        },
        editor: { projection: "spherical", output_width: 2048, output_height: 1024 },
      },
    } as unknown as ProjectStateResponse;

    function Seed() {
      const setProjectState = useAppStore((store) => store.setProjectState);
      React.useEffect(() => {
        setProjectState(projectState);
      }, [setProjectState]);
      return null;
    }

    mockedInvoke.mockImplementation(((cmd: string) => {
      if (cmd === "project_set_photometric" || cmd === "project_set_optimize") {
        return Promise.resolve(projectState);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    }) as typeof appInvoke);

    render(
      <I18nProvider>
        <AppStoreProvider>
          <Seed />
          <PhotometricTabContainer />
        </AppStoreProvider>
      </I18nProvider>,
    );

    // Edit the RAW preprocess draft: explicit strength + highlight recovery.
    fireEvent.change(await screen.findByLabelText("Noise reduction strength"), {
      target: { value: "Low" },
    });
    fireEvent.click(await screen.findByLabelText("Highlight recovery"));

    fireEvent.click(screen.getByRole("button", { name: "Apply Photometric Settings" }));
    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("project_set_photometric", {
        settings: expect.objectContaining({
          raw_preprocess: expect.objectContaining({
            noise_reduction: false,
            ca_removal: false,
            noise_reduction_strength: "Low",
            ca_mode: "LegacyFixed",
            highlight_recovery: true,
          }),
        }),
      });
    });
  });
});

describe("PhotometricTabContainer tonemap persistence (ADR-0014)", () => {
  it("routes the edited operator + white point through project_set_photometric", async () => {
    const projectState = {
      project_path: "/tmp/photometric-demo.aurastitch.json",
      dirty: false,
      project: {
        version: 1,
        stitch_mode: "panorama",
        images: [
          { id: 0, image: { path: "/abs/a.jpg" }, enabled: true },
          { id: 1, image: { path: "/abs/b.jpg" }, enabled: true },
        ],
        lens_groups: [],
        optimize: null,
        photometric: TONEMAP_DRAFT,
        editor: { projection: "spherical", output_width: 2048, output_height: 1024 },
      },
    } as unknown as ProjectStateResponse;

    const seedOnce = vi.fn();
    function Seed() {
      const setProjectState = useAppStore((store) => store.setProjectState);
      React.useEffect(() => {
        setProjectState(projectState);
        seedOnce();
      }, [setProjectState]);
      return null;
    }

    mockedInvoke.mockImplementation(((cmd: string) => {
      if (cmd === "project_set_photometric") {
        return Promise.resolve(projectState);
      }
      if (cmd === "project_set_optimize") {
        return Promise.resolve(projectState);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    }) as typeof appInvoke);

    render(
      <I18nProvider>
        <AppStoreProvider>
          <Seed />
          <PhotometricTabContainer />
        </AppStoreProvider>
      </I18nProvider>,
    );

    // The draft loads from the project state; switch operator + set the shoulder.
    const operator = await screen.findByLabelText("Tone mapper operator");
    fireEvent.change(operator, { target: { value: "extended_reinhard" } });
    fireEvent.change(await screen.findByLabelText("White point"), {
      target: { value: "8" },
    });
    fireEvent.click(screen.getByLabelText("Reduce motion in RAW brackets"));

    fireEvent.click(screen.getByRole("button", { name: "Apply Photometric Settings" }));
    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("project_set_photometric", {
        settings: expect.objectContaining({
          hdr_raw_motion_rejection: true,
          tonemap: expect.objectContaining({
            operator: "extended_reinhard",
            white_point: 8,
            exposure: 0,
            contrast: 1,
            saturation: 1,
            gamma: 2.2,
          }),
        }),
      });
    });
  });
});

const FUSION_DRAFT: PhotometricSettingsV1 = {
  ...TONEMAP_DRAFT,
  tonemap: undefined,
  hdr_workflow: "exposure_fusion",
};

describe("HdrWorkflowSection exposure-fusion sigma/algorithm controls", () => {
  it("shows sigma and algorithm controls only in exposure_fusion mode", () => {
    const updates: PhotometricSettingsV1[] = [];
    const { unmount } = render(
      <SectionHarness
        draft={{ ...FUSION_DRAFT, hdr_workflow: "merge_to_hdr" }}
        onDraft={(d) => updates.push(d)}
      />,
    );
    // merge_to_hdr mode: no fusion controls (tone-mapping block instead).
    expect(screen.queryByLabelText("Sigma (0.01 - 1)")).toBeNull();
    expect(screen.queryByLabelText("Algorithm")).toBeNull();
    unmount();

    render(<SectionHarness draft={FUSION_DRAFT} onDraft={(d) => updates.push(d)} />);
    const sigma = screen.getByLabelText("Sigma (0.01 - 1)");
    // Absent field renders the engine default (blend::score::WELL_EXPOSED_SIGMA).
    expect(sigma).toHaveValue(0.2);
    expect(sigma).toHaveAttribute("min", "0.01");
    expect(sigma).toHaveAttribute("max", "1");
    expect(sigma).toHaveAttribute("step", "0.05");
    expect(screen.getByLabelText("Algorithm")).toHaveValue("default");
  });

  it("edits sigma into the draft with the validated (0, 1] clamp", () => {
    const updates: PhotometricSettingsV1[] = [];
    render(<SectionHarness draft={FUSION_DRAFT} onDraft={(d) => updates.push(d)} />);
    const sigma = screen.getByLabelText("Sigma (0.01 - 1)");

    fireEvent.change(sigma, { target: { value: "0.4" } });
    expect(updates.at(-1)!.exposure_fusion_sigma).toBe(0.4);

    // Out-of-range entries clamp to the validated engine range.
    fireEvent.change(sigma, { target: { value: "5" } });
    expect(updates.at(-1)!.exposure_fusion_sigma).toBe(1);
    fireEvent.change(sigma, { target: { value: "0" } });
    expect(updates.at(-1)!.exposure_fusion_sigma).toBe(0.01);
  });

  it("round-trips the algorithm dropdown (single Default variant today)", () => {
    const updates: PhotometricSettingsV1[] = [];
    render(
      <SectionHarness
        draft={{
          ...FUSION_DRAFT,
          exposure_fusion_algorithm: "default",
          exposure_fusion_sigma: 0.35,
        }}
        onDraft={(d) => updates.push(d)}
      />,
    );
    expect(screen.getByLabelText("Sigma (0.01 - 1)")).toHaveValue(0.35);
    const algorithm = screen.getByLabelText("Algorithm");
    expect(algorithm).toHaveValue("default");
    // The only option is Default; picking it keeps the draft strict.
    expect(screen.getAllByRole("option", { name: "Default" })).toHaveLength(1);
    fireEvent.change(algorithm, { target: { value: "default" } });
    expect(updates.at(-1)!.exposure_fusion_algorithm).toBe("default");
    // An unrelated sigma edit is untouched by the algorithm change.
    expect(updates.at(-1)!.exposure_fusion_sigma).toBe(0.35);
  });

  // Fusion-single (`exposurefusesinglebrackets`): a fusion modifier
  // shown only with the fusion controls; absent field = unchecked.
  it("round-trips the fusion-single checkbox (absent field renders unchecked)", () => {
    const updates: PhotometricSettingsV1[] = [];
    const { unmount } = render(
      <SectionHarness draft={{ ...FUSION_DRAFT }} onDraft={(d) => updates.push(d)} />,
    );
    const box = screen.getByRole("checkbox", {
      name: "Enable Exposure Fusion for single exposures",
    });
    expect(box).not.toBeChecked();
    fireEvent.click(box);
    expect(updates.at(-1)!.exposure_fusion_single).toBe(true);
    unmount();

    render(
      <SectionHarness
        draft={{ ...FUSION_DRAFT, exposure_fusion_single: true }}
        onDraft={(d) => updates.push(d)}
      />,
    );
    const checked = screen.getByRole("checkbox", {
      name: "Enable Exposure Fusion for single exposures",
    });
    expect(checked).toBeChecked();
    fireEvent.click(checked);
    expect(updates.at(-1)!.exposure_fusion_single).toBe(false);
  });

  it("hides the fusion-single checkbox outside exposure_fusion mode", () => {
    render(
      <SectionHarness
        draft={{ ...FUSION_DRAFT, hdr_workflow: "merge_to_hdr" }}
        onDraft={() => {}}
      />,
    );
    expect(
      screen.queryByRole("checkbox", { name: "Enable Exposure Fusion for single exposures" }),
    ).toBeNull();
  });
});
