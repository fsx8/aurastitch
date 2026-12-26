import type { CalibrationSolveResponse, LensGroupV1 } from "../../../app/types";
import type { TrFn } from "./types";

type LensProfilesCalibrationSectionProps = {
  tr: TrFn;
  lensGroups: LensGroupV1[];
  calibLensGroupId: string;
  onChangeCalibLensGroupId: (value: string) => void;
  calibPreset: string;
  onChangeCalibPreset: (value: string) => void;
  onSolveCalibration: () => void;
  calibResult: CalibrationSolveResponse | null;
  calibName: string;
  onChangeCalibName: (value: string) => void;
  calibApplyAfterSave: boolean;
  onChangeCalibApplyAfterSave: (value: boolean) => void;
  onSaveProfile: () => void;
  calibJustApplied: boolean;
  onRollbackCalibration: () => void;
};

export function LensProfilesCalibrationSection(props: LensProfilesCalibrationSectionProps) {
  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="text-base-content mb-2 font-semibold">Calibration Assistant</div>
      <div className="text-base-content/60 mb-3 text-sm">
        Solve a calibration preview (no project mutation), review residuals/coverage, then save a
        reusable lens profile.
      </div>
      {props.lensGroups.length === 0 ? (
        <div className="text-base-content/50 text-sm">(no lens groups in this project)</div>
      ) : (
        <div className="flex flex-col gap-3">
          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">Lens group</span>
            <select
              value={props.calibLensGroupId}
              onChange={(event) => props.onChangeCalibLensGroupId(event.target.value)}
              className="select select-bordered mt-1 w-full"
            >
              {props.lensGroups.map((lensGroup) => (
                <option key={String(lensGroup.id ?? "")} value={String(lensGroup.id ?? "")}>
                  {String(lensGroup.id ?? "")}
                </option>
              ))}
            </select>
          </label>
          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">Preset</span>
            <select
              value={props.calibPreset}
              onChange={(event) => props.onChangeCalibPreset(event.target.value)}
              className="select select-bordered mt-1 w-full"
            >
              <option value="fast">Fast (Focal only)</option>
              <option value="accurate">Accurate (Focal + distortion)</option>
            </select>
          </label>
          <button
            aria-label="Solve Calibration"
            className="btn btn-primary btn-sm self-start"
            onClick={props.onSolveCalibration}
          >
            Solve Calibration Preview
          </button>
          {props.calibResult && (
            <div className="rounded-box border-base-300 border p-3">
              <div className="text-base-content text-sm font-semibold">Validation</div>
              <div className="text-base-content/70 mt-2 text-sm">
                Recommendation:{" "}
                <span className="font-semibold">
                  {String(props.calibResult.analysis?.recommendation?.status ?? "")}
                </span>{" "}
                - {String(props.calibResult.analysis?.recommendation?.message ?? "")}
              </div>
              <div className="text-base-content/60 mt-2 font-mono text-xs">
                mean_err_px=
                {String(props.calibResult.analysis?.metrics?.mean_reprojection_error_px ?? "")}{" "}
                rms_err_px=
                {String(props.calibResult.analysis?.metrics?.rms_reprojection_error_px ?? "")}
                <br />
                coverage_min={String(props.calibResult.analysis?.metrics?.coverage?.min ?? "")}{" "}
                coverage_mean={String(props.calibResult.analysis?.metrics?.coverage?.mean ?? "")}
              </div>
              <div className="text-base-content/80 mt-3 text-sm">
                <div className="mb-1 font-semibold">Proposed intrinsics</div>
                <div className="font-mono text-xs">
                  fx: {String(props.calibResult.before_params?.fx ?? "")} {"->"}{" "}
                  {String(props.calibResult.profile_preview?.params?.fx ?? "")}
                  <br />
                  fy: {String(props.calibResult.before_params?.fy ?? "")} {"->"}{" "}
                  {String(props.calibResult.profile_preview?.params?.fy ?? "")}
                  <br />
                  k1: {String(props.calibResult.before_params?.k1 ?? "")} {"->"}{" "}
                  {String(props.calibResult.profile_preview?.params?.k1 ?? "")}
                  <br />
                  k2: {String(props.calibResult.before_params?.k2 ?? "")} {"->"}{" "}
                  {String(props.calibResult.profile_preview?.params?.k2 ?? "")}
                </div>
              </div>
              <div className="mt-3 flex flex-wrap items-center gap-2">
                <input
                  className="input input-bordered min-w-48 flex-1"
                  value={props.calibName}
                  onChange={(event) => props.onChangeCalibName(event.target.value)}
                  placeholder="Profile name"
                />
                <label className="label cursor-pointer gap-2">
                  <input
                    type="checkbox"
                    className="checkbox checkbox-sm"
                    checked={props.calibApplyAfterSave}
                    onChange={(event) => props.onChangeCalibApplyAfterSave(event.target.checked)}
                  />
                  <span className="label-text text-base-content/70 text-xs">Apply after save</span>
                </label>
                <button className="btn btn-sm btn-primary" onClick={props.onSaveProfile}>
                  Save Profile
                </button>
              </div>
              {props.calibApplyAfterSave ? (
                <div className="text-warning mt-2 text-xs">
                  Applying after save updates the selected lens group immediately, may require
                  re-optimizing alignment, and will refresh dependent caches on the next render.
                </div>
              ) : null}
              {props.calibJustApplied && (
                <div className="alert alert-warning mt-3 items-center justify-between gap-2 py-3">
                  <div className="text-sm">
                    Applied calibration. Rollback is one-click via Undo.
                  </div>
                  <button
                    aria-label="Rollback Calibration"
                    className="btn btn-sm"
                    onClick={props.onRollbackCalibration}
                  >
                    Rollback (Undo)
                  </button>
                </div>
              )}
            </div>
          )}
        </div>
      )}
    </section>
  );
}
