import React, { useEffect, useMemo, useRef, useState } from "react";
import { Modal } from "./Modal";

export type FormDialogField = {
  id: string;
  label: string;
  type: "text" | "number" | "textarea";
  initialValue?: string;
  placeholder?: string;
  description?: string | null;
  rows?: number;
  min?: number;
  step?: number;
  validate?: (value: string, values: Record<string, string>) => string | null;
};

export type FormDialogValidation = {
  fieldErrors?: Record<string, string | null | undefined>;
  formError?: string | null;
};

function initialValues(fields: FormDialogField[]): Record<string, string> {
  const next: Record<string, string> = {};
  for (const field of fields) next[field.id] = field.initialValue ?? "";
  return next;
}

export function FormDialog(props: {
  open: boolean;
  title: string;
  description?: string | null;
  fields: FormDialogField[];
  confirmText?: string;
  cancelText?: string;
  validate?: (values: Record<string, string>) => FormDialogValidation | null;
  onConfirm: (values: Record<string, string>) => void;
  onCancel: () => void;
}) {
  const [values, setValues] = useState<Record<string, string>>(() => initialValues(props.fields));
  const [touched, setTouched] = useState<Record<string, boolean>>({});
  const [submitted, setSubmitted] = useState(false);
  const firstInputRef = useRef<HTMLInputElement | HTMLTextAreaElement | null>(null);

  useEffect(() => {
    if (!props.open) return;
    setValues(initialValues(props.fields));
    setTouched({});
    setSubmitted(false);
    queueMicrotask(() => firstInputRef.current?.focus());
  }, [props.open, props.fields]);

  const validation = useMemo(() => {
    const fieldErrors: Record<string, string | null> = {};
    for (const field of props.fields) {
      fieldErrors[field.id] = field.validate
        ? field.validate(values[field.id] ?? "", values)
        : null;
    }
    const extra = props.validate?.(values) ?? null;
    if (extra?.fieldErrors) {
      for (const [fieldId, message] of Object.entries(extra.fieldErrors)) {
        if (message) fieldErrors[fieldId] = message;
      }
    }
    return {
      fieldErrors,
      formError: extra?.formError ?? null,
    };
  }, [props, values]);

  const canConfirm = useMemo(
    () =>
      Object.values(validation.fieldErrors).every((message) => !message) && !validation.formError,
    [validation],
  );

  return (
    <Modal
      open={props.open}
      title={props.title}
      description={props.description}
      onClose={props.onCancel}
      footer={
        <>
          <button onClick={props.onCancel} className="btn btn-ghost btn-sm">
            {props.cancelText ?? "Cancel"}
          </button>
          <button
            onClick={() => {
              setTouched(Object.fromEntries(props.fields.map((field) => [field.id, true])));
              setSubmitted(true);
              if (!canConfirm) return;
              props.onConfirm(values);
            }}
            disabled={!canConfirm}
            className="btn btn-primary btn-sm"
          >
            {props.confirmText ?? "OK"}
          </button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        {props.fields.map((field, index) => {
          const error = touched[field.id] || submitted ? validation.fieldErrors[field.id] : null;
          const commonProps = {
            value: values[field.id] ?? "",
            placeholder: field.placeholder,
            onChange: (e: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => {
              const nextValue = e.target.value;
              setValues((current) => ({ ...current, [field.id]: nextValue }));
            },
            onBlur: () => setTouched((current) => ({ ...current, [field.id]: true })),
            onKeyDown: (e: React.KeyboardEvent<HTMLInputElement | HTMLTextAreaElement>) => {
              if (field.type === "textarea") return;
              if (e.key !== "Enter") return;
              if (e.metaKey || e.altKey || e.ctrlKey || e.shiftKey) return;
              e.preventDefault();
              setTouched(Object.fromEntries(props.fields.map((item) => [item.id, true])));
              setSubmitted(true);
              if (!canConfirm) return;
              props.onConfirm(values);
            },
            className: `textarea textarea-bordered mt-1 w-full text-sm ${error ? "textarea-error" : ""}`,
          };

          return (
            <label key={field.id} className="form-control text-base-content/75 block text-sm">
              <span className="label-text text-base-content/75 text-sm font-medium">
                {field.label}
              </span>
              {field.type === "textarea" ? (
                <textarea
                  ref={
                    index === 0
                      ? (firstInputRef as React.RefObject<HTMLTextAreaElement>)
                      : undefined
                  }
                  rows={field.rows ?? 6}
                  {...commonProps}
                />
              ) : (
                <input
                  ref={
                    index === 0 ? (firstInputRef as React.RefObject<HTMLInputElement>) : undefined
                  }
                  type={field.type}
                  inputMode={field.type === "number" ? "decimal" : undefined}
                  min={field.min}
                  step={field.step}
                  {...commonProps}
                  className={`input input-bordered mt-1 w-full text-sm ${error ? "input-error" : ""}`}
                />
              )}
              {field.description ? (
                <div className="text-base-content/60 mt-1 text-xs">{field.description}</div>
              ) : null}
              {error ? <div className="text-error mt-1 text-xs">{error}</div> : null}
            </label>
          );
        })}
        {validation.formError ? (
          <div className="text-error text-sm">{validation.formError}</div>
        ) : null}
      </div>
    </Modal>
  );
}
