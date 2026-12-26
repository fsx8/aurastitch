import React, { useEffect, useMemo, useRef, useState } from "react";
import { Modal } from "./Modal";

export function PromptDialog(props: {
  open: boolean;
  title: string;
  label: string;
  description?: string | null;
  initialValue?: string;
  placeholder?: string;
  multiline?: boolean;
  inputType?: "text" | "number";
  confirmText?: string;
  cancelText?: string;
  validate?: (value: string) => string | null;
  onConfirm: (value: string) => void;
  onCancel: () => void;
}) {
  const {
    open,
    title,
    label,
    description,
    initialValue,
    placeholder,
    multiline,
    inputType,
    confirmText,
    cancelText,
    validate,
    onConfirm,
    onCancel,
  } = props;
  const [value, setValue] = useState(initialValue ?? "");
  const [touched, setTouched] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const textAreaRef = useRef<HTMLTextAreaElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setValue(initialValue ?? "");
    setTouched(false);
    queueMicrotask(() => {
      if (multiline) {
        textAreaRef.current?.focus();
        return;
      }
      inputRef.current?.focus();
    });
  }, [initialValue, multiline, open]);

  const err = useMemo(() => {
    const msg = validate ? validate(value) : null;
    return touched ? msg : null;
  }, [touched, validate, value]);

  const canConfirm = useMemo(() => {
    if (!validate) return true;
    return validate(value) === null;
  }, [validate, value]);

  return (
    <Modal
      open={open}
      title={title}
      description={description}
      onClose={onCancel}
      footer={
        <>
          <button onClick={onCancel} className="btn btn-ghost btn-sm">
            {cancelText ?? "Cancel"}
          </button>
          <button
            onClick={() => {
              setTouched(true);
              if (!canConfirm) return;
              onConfirm(value);
            }}
            disabled={!canConfirm}
            className="btn btn-primary btn-sm"
          >
            {confirmText ?? "OK"}
          </button>
        </>
      }
    >
      <label className="form-control block text-sm text-base-content/75">
        <span className="label-text text-sm font-medium text-base-content/75">{label}</span>
        {multiline ? (
          <textarea
            ref={textAreaRef}
            value={value}
            placeholder={placeholder}
            onChange={(e) => setValue(e.target.value)}
            onBlur={() => setTouched(true)}
            className="textarea textarea-bordered mt-1 h-36 w-full font-mono text-sm"
          />
        ) : (
          <input
            ref={inputRef}
            type={inputType ?? "text"}
            value={value}
            placeholder={placeholder}
            onChange={(e) => setValue(e.target.value)}
            onBlur={() => setTouched(true)}
            onKeyDown={(e) => {
              if (e.key !== "Enter") return;
              if (e.metaKey || e.altKey || e.ctrlKey || e.shiftKey) return;
              e.preventDefault();
              setTouched(true);
              if (!canConfirm) return;
              onConfirm(value);
            }}
            className={`input input-bordered mt-1 w-full text-sm ${err ? "input-error" : ""}`}
          />
        )}
      </label>
      {err ? (
        <div className="mt-2 text-sm text-error">{err}</div>
      ) : null}
    </Modal>
  );
}
