import React, { useEffect, useMemo, useState } from "react";
import { Modal } from "./Modal";

export type CameraOverrideValue = {
  camera_make?: string | null;
  camera_model?: string | null;
  lens_name?: string | null;
  sensor_width_mm?: number | null;
  sensor_height_mm?: number | null;
} | null;

function parseNumberOrNull(raw: string): number | null {
  const s = raw.trim();
  if (!s) return null;
  const n = Number(s);
  if (!Number.isFinite(n)) return NaN;
  return n;
}

export function CameraOverrideDialog(props: {
  open: boolean;
  title: string;
  initialValue?: CameraOverrideValue;
  onCancel: () => void;
  onApply: (value: CameraOverrideValue) => void;
}) {
  const [make, setMake] = useState("");
  const [model, setModel] = useState("");
  const [lens, setLens] = useState("");
  const [w, setW] = useState("");
  const [h, setH] = useState("");
  const [touched, setTouched] = useState(false);

  useEffect(() => {
    if (!props.open) return;
    const v = props.initialValue ?? null;
    setMake(v?.camera_make ?? "");
    setModel(v?.camera_model ?? "");
    setLens(v?.lens_name ?? "");
    setW(
      v?.sensor_width_mm === null || v?.sensor_width_mm === undefined
        ? ""
        : String(v.sensor_width_mm),
    );
    setH(
      v?.sensor_height_mm === null || v?.sensor_height_mm === undefined
        ? ""
        : String(v.sensor_height_mm),
    );
    setTouched(false);
  }, [props.open, props.initialValue]);

  const validation = useMemo(() => {
    const width = parseNumberOrNull(w);
    const height = parseNumberOrNull(h);
    const errors: {
      width?: string;
      height?: string;
      form?: string;
    } = {};
    if (Number.isNaN(width)) errors.width = "Enter a numeric width.";
    if (Number.isNaN(height)) errors.height = "Enter a numeric height.";
    const hasW = width !== null;
    const hasH = height !== null;
    if (hasW !== hasH) {
      errors.width = errors.width ?? "Width and height must be provided together.";
      errors.height = errors.height ?? "Width and height must be provided together.";
    }
    if (width !== null && width <= 0) errors.width = "Sensor width must be greater than 0.";
    if (height !== null && height <= 0) errors.height = "Sensor height must be greater than 0.";
    const value = {
      camera_make: make.trim() ? make.trim() : null,
      camera_model: model.trim() ? model.trim() : null,
      lens_name: lens.trim() ? lens.trim() : null,
      sensor_width_mm: width,
      sensor_height_mm: height,
    };
    const hasValues = !!(
      value.camera_make ||
      value.camera_model ||
      value.lens_name ||
      value.sensor_width_mm ||
      value.sensor_height_mm
    );
    const ok = !errors.width && !errors.height && !errors.form;
    return { ok, errors, value: hasValues ? value : null } as const;
  }, [h, lens, make, model, w]);

  return (
    <Modal
      open={props.open}
      title={props.title}
      description="Overrides take precedence over EXIF and database matches. Leave fields blank to clear a value."
      onClose={props.onCancel}
      footer={
        <>
          <button onClick={props.onCancel} className="btn btn-ghost btn-sm">
            Cancel
          </button>
          <button
            onClick={() => {
              setTouched(true);
              if (!validation.ok) return;
              props.onApply(validation.value);
            }}
            disabled={!validation.ok}
            className="btn btn-primary btn-sm"
          >
            Apply
          </button>
        </>
      }
    >
      <div className="grid gap-3 md:grid-cols-2">
        <label className="form-control text-base-content/75 text-sm">
          <span className="label-text text-base-content/75 text-sm font-medium">Camera make</span>
          <input
            value={make}
            onChange={(e) => setMake(e.target.value)}
            onBlur={() => setTouched(true)}
            className="input input-bordered mt-1 w-full text-sm"
          />
        </label>
        <label className="form-control text-base-content/75 text-sm">
          <span className="label-text text-base-content/75 text-sm font-medium">Camera model</span>
          <input
            value={model}
            onChange={(e) => setModel(e.target.value)}
            onBlur={() => setTouched(true)}
            className="input input-bordered mt-1 w-full text-sm"
          />
        </label>
        <label className="form-control text-base-content/75 text-sm md:col-span-2">
          <span className="label-text text-base-content/75 text-sm font-medium">Lens name</span>
          <input
            value={lens}
            onChange={(e) => setLens(e.target.value)}
            onBlur={() => setTouched(true)}
            className="input input-bordered mt-1 w-full text-sm"
          />
        </label>
        <label className="form-control text-base-content/75 text-sm">
          <span className="label-text text-base-content/75 text-sm font-medium">
            Sensor width (mm)
          </span>
          <input
            inputMode="decimal"
            value={w}
            onChange={(e) => setW(e.target.value)}
            onBlur={() => setTouched(true)}
            placeholder="e.g. 35.7"
            className={`input mt-1 w-full text-sm ${touched && validation.errors.width ? "input-error input-bordered" : "input-bordered"}`}
          />
          {touched && validation.errors.width ? (
            <div className="text-error mt-1 text-xs">{validation.errors.width}</div>
          ) : null}
        </label>
        <label className="form-control text-base-content/75 text-sm">
          <span className="label-text text-base-content/75 text-sm font-medium">
            Sensor height (mm)
          </span>
          <input
            inputMode="decimal"
            value={h}
            onChange={(e) => setH(e.target.value)}
            onBlur={() => setTouched(true)}
            placeholder="e.g. 23.8"
            className={`input mt-1 w-full text-sm ${touched && validation.errors.height ? "input-error input-bordered" : "input-bordered"}`}
          />
          {touched && validation.errors.height ? (
            <div className="text-error mt-1 text-xs">{validation.errors.height}</div>
          ) : null}
        </label>
      </div>
      {touched && validation.errors.form ? (
        <div className="text-error mt-3 text-sm">{validation.errors.form}</div>
      ) : null}
    </Modal>
  );
}
