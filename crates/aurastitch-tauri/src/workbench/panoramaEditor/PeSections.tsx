/**
 * PE sidebar sections (plus the quieter AuraStitch
 * section). Five sections wired to the existing editor
 * IPC, plus the AuraStitch extras rehost (parallax inspection, masking
 * entries, annotations pointer). Accordion collapse.
 */

import React from "react";
import { useAppStore } from "../../app/store";
import type {
  ParallaxSettingsV1,
  PhotometricSettingsV1,
  ProjectImageV1,
  ProjectStateResponse,
} from "../../app/types";
import { useTr } from "../../i18n";
import { errorMessage } from "../../lib/errors";
import { cn } from "../../lib/ui";
import { appInvoke } from "../../runtime";
import { normalizeProjectionId, projectionWireValue } from "../renderer/interop";
import { PROJECTION_DROPDOWN_ORDER, type ProjectionId } from "../renderer/math/projections";
import { PtButton } from "../widgets/PtButton";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtDropdown } from "../widgets/PtDropdown";
import { PtNumberField } from "../widgets/PtNumberField";
import { DEFAULT_PARALLAX_SETTINGS, normalizeParallax } from "./inspection/parallax";
import { ParallaxPanel } from "./inspection/ParallaxPanel";
import { ParallaxRectDialog } from "./inspection/ParallaxRectDialog";
import { MaskingPeSection } from "./PeMaskingSection";
import {
  fusionSectionEnabled,
  PeExposureFusionSection,
  PeTonemapSection,
  PeWhiteBalanceSection,
  tonemapSectionEnabled,
  whiteBalanceSectionEnabled,
} from "./PePhotometricSections";
import { PeSeamSection } from "./PeSeamSection";
import { useCoalescedSlider } from "./useCoalescedSlider";

export type PeSectionId =
  | "display"
  | "projection"
  | "blending"
  | "numerical_transform"
  | "tone_mapping"
  | "exposure_fusion"
  | "white_balance"
  | "post_process"
  | "aurastitch"
  | "seam";

/** Shared Seam-tool state (owned by the window, consumed by the section and
 * the canvas's paint gesture). */
export type PeSeamToolState = {
  targetImageId: number | null;
  setTargetImageId: (id: number | null) => void;
  brushRadius: number;
  setBrushRadius: (r: number) => void;
  eraser: boolean;
  setEraser: (v: boolean) => void;
  /** True while the post-stroke re-solve settle frame is in flight. */
  resolving: boolean;
};

export type PeSectionsProps = {
  projectState: ProjectStateResponse;
  activeSection: PeSectionId | null;
  onSelectSection: (id: PeSectionId) => void;
  /** View-local exposure (EV) — live, view-level. */
  exposureEv: number;
  onExposureEv: (ev: number) => void;
  onApplyState: (state: ProjectStateResponse) => void;
  onError: (message: string) => void;
  /** numerical-transform focus request from Tools ▸ Numerical Transform. */
  numericalFocusToken: number;
  /** Merged photometric carrying the in-flight slider draft (the
   * canvas's frontend-only live preview reads it), or null when no gesture
   * is active. */
  onPhotometricDraftChange?: (photometric: PhotometricSettingsV1 | null) => void;
  /** Seam-tool state (seam-editing E2); required for the `seam` section. */
  seam?: PeSeamToolState;
  /** Enabled images (the seam ownership selector lists these). */
  seamImages?: ProjectImageV1[];
};

const PROJECTION_LABELS: Record<ProjectionId, string> = {
  rectilinear: "Rectilinear",
  cylindrical: "Cylindrical",
  spherical: "Equirectangular",
  circular_fisheye: "Circular fisheye",
  fullframe_fisheye: "Full frame fisheye",
  stereographic: "Stereographic",
  stereographic_down: "Stereographic down",
  mercator: "Mercator",
  vedutismo: "Vedutismo",
  transverse_equirectangular: "Transverse equirectangular",
  transverse_cylindrical: "Transverse cylindrical",
  transverse_mercator: "Transverse mercator",
  transverse_vedutismo: "Transverse vedutismo",
};

const COMPRESSION_FIELD: Partial<
  Record<
    ProjectionId,
    | "equirectangular_compression"
    | "cylindrical_compression"
    | "mercator_compression"
    | "vedutismo_compression"
  >
> = {
  spherical: "equirectangular_compression",
  transverse_equirectangular: "equirectangular_compression",
  cylindrical: "cylindrical_compression",
  transverse_cylindrical: "cylindrical_compression",
  mercator: "mercator_compression",
  transverse_mercator: "mercator_compression",
  vedutismo: "vedutismo_compression",
  transverse_vedutismo: "vedutismo_compression",
};

/** Vertical FoV from the HFOV + canvas aspect (display value). */
function verticalFov(hfovDeg: number, baseW: number, baseH: number): number {
  const aspect = baseH / Math.max(1, baseW);
  return 2 * Math.atan(Math.tan((hfovDeg * Math.PI) / 360) * aspect) * (180 / Math.PI);
}

export function PeSections(props: PeSectionsProps) {
  const tr = useTr();
  const editor = props.projectState.project.editor;
  const projectionId = normalizeProjectionId(editor.projection);
  const photometric = props.projectState.project.photometric;

  // `enabled` renders the header enable dot (green = the section's
  // processing is active under the current project settings, gray = off).
  // Set only on the photometric sections; the older sections keep
  // no dot (their gating lives in their bodies).
  const sections: Array<{ id: PeSectionId; label: string; enabled?: boolean }> = [
    { id: "display", label: tr("Display") },
    { id: "projection", label: tr("Projection") },
    {
      id: "blending",
      label: tr("Blending"),
      // The Blending header dot tracks seam processing being active.
      enabled: photometric.seam === "on",
    },
    { id: "numerical_transform", label: tr("Numerical transform") },
    {
      id: "tone_mapping",
      label: tr("Tone mapping"),
      enabled: tonemapSectionEnabled(photometric),
    },
    {
      id: "exposure_fusion",
      label: tr("Exposure fusion"),
      enabled: fusionSectionEnabled(photometric),
    },
    {
      id: "white_balance",
      label: tr("White balance"),
      enabled: whiteBalanceSectionEnabled(photometric),
    },
    { id: "post_process", label: tr("Post Process") },
    { id: "aurastitch", label: tr("AuraStitch") },
    { id: "seam", label: tr("Seam") },
  ];

  return (
    <div className="pe-sidebar" data-testid="pe-sidebar">
      {sections.map((section) => {
        const expanded = props.activeSection === section.id;
        return (
          <div key={section.id} className="pe-section">
            <button
              type="button"
              className={cn("pe-section-header", expanded && "pe-section-header-active")}
              aria-expanded={expanded}
              data-testid={`pe-section-${section.id}`}
              onClick={() => props.onSelectSection(section.id)}
            >
              <span className="pe-section-caret">{expanded ? "▾" : "▸"}</span>
              {section.label}
              {section.enabled !== undefined ? (
                <span
                  className={cn("pe-section-dot", section.enabled && "pe-section-dot-on")}
                  aria-hidden="true"
                  data-testid={`pe-section-dot-${section.id}`}
                />
              ) : null}
            </button>
            {expanded ? (
              <div className="pe-section-body">
                {section.id === "display" ? (
                  <DisplaySection exposureEv={props.exposureEv} onExposureEv={props.onExposureEv} />
                ) : null}
                {section.id === "projection" ? (
                  <ProjectionSection
                    projectionId={projectionId}
                    editor={editor}
                    onApplyState={props.onApplyState}
                    onError={props.onError}
                  />
                ) : null}
                {section.id === "blending" ? (
                  <BlendingSection
                    projectState={props.projectState}
                    onApplyState={props.onApplyState}
                    onError={props.onError}
                  />
                ) : null}
                {section.id === "numerical_transform" ? (
                  <NumericalTransformSection
                    editor={editor}
                    focusToken={props.numericalFocusToken}
                    onApplyState={props.onApplyState}
                    onError={props.onError}
                  />
                ) : null}
                {section.id === "tone_mapping" ? (
                  <PeTonemapSection
                    projectState={props.projectState}
                    onApplyState={props.onApplyState}
                    onError={props.onError}
                  />
                ) : null}
                {section.id === "exposure_fusion" ? (
                  <PeExposureFusionSection
                    projectState={props.projectState}
                    onApplyState={props.onApplyState}
                    onError={props.onError}
                  />
                ) : null}
                {section.id === "white_balance" ? (
                  <PeWhiteBalanceSection
                    projectState={props.projectState}
                    onApplyState={props.onApplyState}
                    onError={props.onError}
                    onPhotometricDraftChange={props.onPhotometricDraftChange}
                  />
                ) : null}
                {section.id === "post_process" ? (
                  <PostProcessSection
                    projectState={props.projectState}
                    onApplyState={props.onApplyState}
                    onError={props.onError}
                    onPhotometricDraftChange={props.onPhotometricDraftChange}
                  />
                ) : null}
                {section.id === "aurastitch" ? (
                  <AuraStitchSection
                    projectState={props.projectState}
                    onApplyState={props.onApplyState}
                    onError={props.onError}
                  />
                ) : null}
                {section.id === "seam" && props.seam ? (
                  <PeSeamSection
                    projectState={props.projectState}
                    images={props.seamImages ?? props.projectState.project.images}
                    targetImageId={props.seam.targetImageId}
                    setTargetImageId={props.seam.setTargetImageId}
                    brushRadius={props.seam.brushRadius}
                    setBrushRadius={props.seam.setBrushRadius}
                    eraser={props.seam.eraser}
                    setEraser={props.seam.setEraser}
                    resolving={props.seam.resolving}
                    onApplyState={props.onApplyState}
                    onError={props.onError}
                  />
                ) : null}
              </div>
            ) : null}
          </div>
        );
      })}
    </div>
  );
}

function DisplaySection(props: { exposureEv: number; onExposureEv: (ev: number) => void }) {
  const tr = useTr();
  return (
    <div className="pe-field-row">
      <span className="pe-field-label">{tr("Exposure:")}</span>
      <input
        type="range"
        className="pe-range"
        min={-3}
        max={3}
        step={0.1}
        value={props.exposureEv}
        aria-label={tr("Display exposure (view only)")}
        onChange={(event) => props.onExposureEv(Number(event.target.value))}
      />
      <span className="pe-value">
        {props.exposureEv.toFixed(1)} {tr("EV")}
      </span>
    </div>
  );
}

function ProjectionSection(props: {
  projectionId: ProjectionId;
  editor: ProjectStateResponse["project"]["editor"];
  onApplyState: (state: ProjectStateResponse) => void;
  onError: (message: string) => void;
}) {
  const tr = useTr();
  const editor = props.editor;
  const hfov = editor.rectilinear_hfov_deg ?? 90;
  const vfov = verticalFov(hfov, editor.output_width, editor.output_height);
  const compressionField = COMPRESSION_FIELD[props.projectionId];
  const compression = compressionField ? (editor.projection_settings?.[compressionField] ?? 0) : 0;
  const [presetOpen, setPresetOpen] = React.useState(false);

  const setProjection = async (id: ProjectionId) => {
    try {
      const state = await appInvoke<ProjectStateResponse>("editor_set_projection", {
        projection: projectionWireValue(id),
      });
      props.onApplyState(state);
    } catch (error) {
      props.onError(errorMessage(error));
    }
  };
  const setHfov = async (value: number) => {
    try {
      const state = await appInvoke<ProjectStateResponse>("editor_set_rectilinear_hfov", {
        hfov_deg: value,
      });
      props.onApplyState(state);
    } catch (error) {
      props.onError(errorMessage(error));
    }
  };
  const setCompression = async (value: number) => {
    if (!compressionField) return;
    try {
      const state = await appInvoke<ProjectStateResponse>("editor_set_projection_compression", {
        projection: projectionWireValue(props.projectionId),
        compression: value,
      });
      props.onApplyState(state);
    } catch (error) {
      props.onError(errorMessage(error));
    }
  };
  // One drag = one backend commit (compression has no live canvas
  // preview — the draft only keeps the slider display stable while dragging).
  const compressionSlider = useCoalescedSlider({
    value: compression,
    commit: async (value) => {
      await setCompression(value);
      return true;
    },
  });

  return (
    <>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Projection:")}</span>
        <PtDropdown
          value={props.projectionId}
          options={PROJECTION_DROPDOWN_ORDER.map((id) => ({
            value: id,
            label: tr(PROJECTION_LABELS[id]),
          }))}
          onChange={(value) => void setProjection(value as ProjectionId)}
        />
      </div>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Field of view:")}</span>
        <PtNumberField
          value={Math.round(hfov * 10) / 10}
          min={1}
          max={179}
          step={0.1}
          disabled={props.projectionId !== "rectilinear"}
          title={tr("Horizontal field of view (rectilinear only).")}
          onCommit={(value) => void setHfov(value)}
        />
        <span>x</span>
        <span className="pe-value">{Math.round(vfov * 10) / 10} °</span>
      </div>
      {compressionField ? (
        <div className="pe-field-row">
          <span className="pe-field-label">{tr("Compression:")}</span>
          <input
            type="range"
            className="pe-range"
            min={0}
            max={1}
            step={0.01}
            {...compressionSlider.sliderProps}
            aria-label={tr("Projection compression")}
          />
          <span className="pe-value">
            {Math.round((compressionSlider.draft ?? compression) * 100) / 100}
          </span>
        </div>
      ) : null}
      <div className="pe-field-row">
        <PtButton onClick={() => setPresetOpen((open) => !open)}>{tr("Preset")}</PtButton>
        {presetOpen ? (
          <PtDropdown
            value=""
            options={[
              { value: "rect-90", label: tr("Rectilinear 90°") },
              { value: "cyl-full", label: tr("Cylindrical 360°") },
              { value: "equi-full", label: tr("Equirectangular 360° x 180°") },
            ]}
            onChange={(value) => {
              setPresetOpen(false);
              if (value === "rect-90") {
                void setProjection("rectilinear");
                void setHfov(90);
              } else if (value === "cyl-full") {
                void setProjection("cylindrical");
              } else if (value === "equi-full") {
                void setProjection("spherical");
              }
            }}
          />
        ) : null}
      </div>
    </>
  );
}

function BlendingSection(props: {
  projectState: ProjectStateResponse;
  onApplyState: (state: ProjectStateResponse) => void;
  onError: (message: string) => void;
}) {
  const tr = useTr();
  const photometric = props.projectState.project.photometric;
  const exposureCompensation = photometric.exposure_mode !== "off";
  // Blending ▸ "Find optimum seams"
  // is bound to the `photometric.seam` field. The
  // schema default stays "off" (the seam solvers are opt-in until their
  // quality gates mature), so the checkbox shows the real project state.
  const findOptimumSeams = photometric.seam === "on";

  const patch = async (updates: Partial<typeof photometric>) => {
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_photometric", {
        settings: { ...photometric, ...updates },
      });
      props.onApplyState(state);
    } catch (error) {
      props.onError(errorMessage(error));
    }
  };

  return (
    <>
      <div className="pe-field-row">
        <PtCheckbox
          label={tr("Find optimum seams")}
          checked={findOptimumSeams}
          onChange={(checked) => void patch({ seam: checked ? "on" : "off" })}
          title={tr(
            "Overlapping images are analyzed and the seam is placed such that it becomes least noticeable. Applies at the next render.",
          )}
        />
      </div>
      <div className="pe-disclosure" data-testid="pe-blending-seamfinding-note">
        ⓘ{" "}
        {tr(
          "With seam finding off, overlaps crossfade by feather weight and each image's per-image Blend Priority (Image Parameters) scales its share.",
        )}
      </div>
      <PtCheckbox
        label={tr("Exposure compensation")}
        checked={exposureCompensation}
        onChange={(checked) => void patch({ exposure_mode: checked ? "auto" : "off" })}
        title={tr("Solved per-image exposure gains (applied in the blended view).")}
      />
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Blender:")}</span>
        <PtDropdown
          value={photometric.zero_overlap ? "zero_overlap" : photometric.blend}
          options={[
            { value: "feather", label: tr("Feather") },
            { value: "multiband", label: tr("Multiband") },
            { value: "gradient", label: tr("Gradient (8-bit output)") },
            { value: "zero_overlap", label: tr("Zero overlap") },
          ]}
          onChange={(value) => {
            if (value === "zero_overlap") {
              void patch({ zero_overlap: true });
            } else {
              void patch({ zero_overlap: false, blend: value });
            }
          }}
        />
      </div>
      <div className="pe-disclosure">
        ⓘ{" "}
        {tr(
          "Live blend is preview-grade: feather × gain weights only. Mask and seam-transition weights, multiband and fusion refinements render on settle.",
        )}
      </div>
    </>
  );
}

function NumericalTransformSection(props: {
  editor: ProjectStateResponse["project"]["editor"];
  focusToken: number;
  onApplyState: (state: ProjectStateResponse) => void;
  onError: (message: string) => void;
}) {
  const tr = useTr();
  const inputRef = React.useRef<HTMLInputElement | null>(null);
  const [yaw, setYaw] = React.useState(0);
  const [pitch, setPitch] = React.useState(0);
  const [roll, setRoll] = React.useState(0);

  // Tools ▸ Numerical Transform focuses the yaw field.
  React.useEffect(() => {
    if (props.focusToken > 0) inputRef.current?.focus();
  }, [props.focusToken]);

  const apply = async () => {
    try {
      const state = await appInvoke<ProjectStateResponse>("editor_set_rotation", {
        yaw_deg: props.editor.global_yaw_deg + yaw,
        pitch_deg: props.editor.global_pitch_deg + pitch,
        roll_deg: props.editor.global_roll_deg + roll,
      });
      props.onApplyState(state);
      setYaw(0);
      setPitch(0);
      setRoll(0);
    } catch (error) {
      props.onError(errorMessage(error));
    }
  };
  const resetPitch = async () => {
    try {
      const state = await appInvoke<ProjectStateResponse>("editor_set_rotation", {
        yaw_deg: props.editor.global_yaw_deg,
        pitch_deg: 0,
        roll_deg: props.editor.global_roll_deg,
      });
      props.onApplyState(state);
      setPitch(0);
    } catch (error) {
      props.onError(errorMessage(error));
    }
  };

  return (
    <>
      <div className="pe-field-label">{tr("Shift the panorama by:")}</div>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Yaw:")}</span>
        <PtNumberField value={yaw} min={-360} max={360} step={0.1} onCommit={setYaw} />
        <PtButton onClick={() => void apply()}>{tr("Apply")}</PtButton>
      </div>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Pitch:")}</span>
        <PtNumberField value={pitch} min={-90} max={90} step={0.1} onCommit={setPitch} />
        <PtButton onClick={() => void resetPitch()}>{tr("Reset")}</PtButton>
      </div>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Roll:")}</span>
        <PtNumberField value={roll} min={-180} max={180} step={0.1} onCommit={setRoll} />
      </div>
    </>
  );
}

function PostProcessSection(props: {
  projectState: ProjectStateResponse;
  onApplyState: (state: ProjectStateResponse) => void;
  onError: (message: string) => void;
  /** Merged photometric draft callback (the live tonemap preview). */
  onPhotometricDraftChange?: (photometric: PhotometricSettingsV1 | null) => void;
}) {
  const tr = useTr();
  const photometric = props.projectState.project.photometric;
  const tonemap = photometric.tonemap ?? { exposure: 0, contrast: 0, saturation: 1, gamma: 1 };
  const asShot = photometric.wb_kelvin === 0 && photometric.wb_tint === 0;

  const patchTonemap = (updates: Partial<typeof tonemap>) => {
    void (async () => {
      try {
        const state = await appInvoke<ProjectStateResponse>("project_set_photometric", {
          settings: { ...photometric, tonemap: { ...tonemap, ...updates } },
        });
        props.onApplyState(state);
      } catch (error) {
        props.onError(errorMessage(error));
      }
    })();
  };

  // One drag = one backend commit per slider; each drag's draft rides
  // the frontend-only tonemap preview (the merged photometric reports the
  // pending tonemap so `photometricPreview.ts` shows the delta live).
  const tonemapDraft = (
    field: "exposure" | "contrast" | "gamma" | "saturation",
    value: number | null,
  ) =>
    props.onPhotometricDraftChange?.(
      value === null ? null : { ...photometric, tonemap: { ...tonemap, [field]: value } },
    );
  const exposureSlider = useCoalescedSlider({
    value: tonemap.exposure,
    commit: async (value) => {
      patchTonemap({ exposure: value });
      return true;
    },
    onDraftPreview: (value) => tonemapDraft("exposure", value),
  });
  const contrastSlider = useCoalescedSlider({
    value: tonemap.contrast,
    commit: async (value) => {
      patchTonemap({ contrast: value });
      return true;
    },
    onDraftPreview: (value) => tonemapDraft("contrast", value),
  });
  const gammaSlider = useCoalescedSlider({
    value: tonemap.gamma,
    commit: async (value) => {
      patchTonemap({ gamma: value });
      return true;
    },
    onDraftPreview: (value) => tonemapDraft("gamma", value),
  });
  const saturationSlider = useCoalescedSlider({
    value: tonemap.saturation,
    commit: async (value) => {
      patchTonemap({ saturation: value });
      return true;
    },
    onDraftPreview: (value) => tonemapDraft("saturation", value),
  });

  const curvePoints = React.useMemo(() => {
    // Linear-to-toned transfer for the current params (static plot; the
    // draggable curve editor is the Exposure panel's E6 surface).
    const pts: string[] = [];
    for (let i = 0; i <= 20; i++) {
      const x = i / 20;
      const shaped = Math.pow(
        Math.max(0, Math.min(1, x * Math.pow(2, tonemap.exposure))),
        1 / Math.max(0.01, tonemap.gamma || 1),
      );
      const contrasted = Math.max(0, Math.min(1, (shaped - 0.5) * (1 + tonemap.contrast) + 0.5));
      pts.push(`${(x * 100).toFixed(1)},${((1 - contrasted) * 100).toFixed(1)}`);
    }
    return pts.join(" ");
  }, [tonemap.exposure, tonemap.contrast, tonemap.gamma]);

  return (
    <>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Exposure:")}</span>
        <input
          type="range"
          className="pe-range"
          min={-4}
          max={4}
          step={0.05}
          {...exposureSlider.sliderProps}
          aria-label={tr("Post-process exposure")}
        />
        <span className="pe-value">{(exposureSlider.draft ?? tonemap.exposure).toFixed(2)}</span>
      </div>
      <PtCheckbox
        label={tr("White balance: As shot")}
        checked={asShot}
        disabled
        onChange={() => {}}
        title={tr("White-balance edits live in the Exposure panel and the droppers.")}
      />
      <div className="pe-field-label">{tr("Toning curve")}</div>
      <svg className="pe-toning-curve" role="img" aria-label={tr("Toning curve")}>
        <polyline points={curvePoints} fill="none" stroke="var(--pt-active-mark)" strokeWidth="2" />
      </svg>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Shape:")}</span>
        <input
          type="range"
          className="pe-range"
          min={-1}
          max={1}
          step={0.01}
          {...contrastSlider.sliderProps}
          aria-label={tr("Tone shape")}
        />
        <span className="pe-value">{(contrastSlider.draft ?? tonemap.contrast).toFixed(2)}</span>
      </div>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Shift:")}</span>
        <input
          type="range"
          className="pe-range"
          min={0.25}
          max={4}
          step={0.01}
          {...gammaSlider.sliderProps}
          aria-label={tr("Tone shift")}
        />
        <span className="pe-value">{(gammaSlider.draft ?? tonemap.gamma).toFixed(2)}</span>
      </div>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Saturation")}</span>
        <input
          type="range"
          className="pe-range"
          min={0}
          max={2}
          step={0.01}
          {...saturationSlider.sliderProps}
          aria-label={tr("Saturation")}
        />
        <span className="pe-value">
          {Math.round((saturationSlider.draft ?? tonemap.saturation) * 100)}%
        </span>
      </div>
      <div className="pe-icon-row">
        <PtButton
          title={tr("Reset post-process to defaults")}
          onClick={() => patchTonemap({ exposure: 0, contrast: 0, saturation: 1, gamma: 1 })}
        >
          {tr("Reset")}
        </PtButton>
      </div>
    </>
  );
}

/** The quieter AuraStitch 6th section (parallax rehost + masking entries). */
export function AuraStitchSection(props: {
  projectState: ProjectStateResponse;
  onApplyState: (state: ProjectStateResponse) => void;
  onError: (message: string) => void;
}) {
  const tr = useTr();
  const simpleMode = useAppStore(
    (store) =>
      (store.projectState?.preferences?.ui_mode ?? store.prefsDraft?.ui_mode ?? "advanced") ===
      "simple",
  );
  const project = props.projectState.project;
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
        simpleMode={simpleMode}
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
              props.onApplyState(state);
            } catch (error) {
              props.onError(errorMessage(error));
            }
          })();
        }}
      />
      <MaskingPeSection
        projectState={props.projectState}
        onApplyState={props.onApplyState}
        onError={props.onError}
      />
      <div className="pe-disclosure">
        {tr("Mask painting targets the selected image; smart-mask suggestions apply from here.")}
      </div>
    </>
  );
}
