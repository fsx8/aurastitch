import React, { useMemo, useRef, useState } from "react";
import { Modal } from "./Modal";

export function ConfirmDialog(props: {
  open: boolean;
  title: string;
  message: string;
  confirmText?: string;
  cancelText?: string;
  danger?: boolean;
  defaultAction?: "confirm" | "cancel";
  /** Optional "don't show again" style checkbox rendered under the message. */
  checkboxLabel?: string;
  onConfirm: (checkboxChecked: boolean) => void;
  onCancel: () => void;
}) {
  const confirmRef = useRef<HTMLButtonElement | null>(null);
  const cancelRef = useRef<HTMLButtonElement | null>(null);
  const [checkboxChecked, setCheckboxChecked] = useState(false);
  const defaultAction = useMemo(() => {
    if (props.defaultAction) return props.defaultAction;
    return props.danger ? "cancel" : "confirm";
  }, [props.defaultAction, props.danger]);

  const focusRef = defaultAction === "confirm" ? confirmRef : cancelRef;

  return (
    <Modal
      open={props.open}
      title={props.title}
      onClose={props.onCancel}
      initialFocus="auto"
      initialFocusRef={focusRef}
      footer={
        <>
          <button ref={cancelRef} onClick={props.onCancel} className="btn btn-ghost btn-sm">
            {props.cancelText ?? "Cancel"}
          </button>
          <button
            ref={confirmRef}
            onClick={() => props.onConfirm(checkboxChecked)}
            className={`btn btn-sm ${props.danger ? "btn-error" : "btn-primary"}`}
          >
            {props.confirmText ?? "Confirm"}
          </button>
        </>
      }
    >
      <div
        className="text-base-content/85 text-sm whitespace-pre-wrap"
        onKeyDown={(e) => {
          if (e.key !== "Enter") return;
          if (e.metaKey || e.altKey || e.ctrlKey || e.shiftKey) return;
          const target = e.target as HTMLElement | null;
          const tag = (target?.tagName ?? "").toLowerCase();
          if (tag === "textarea") return;
          e.preventDefault();
          if (defaultAction === "confirm") props.onConfirm(checkboxChecked);
          else props.onCancel();
        }}
      >
        {props.message}
      </div>
      {props.checkboxLabel ? (
        <label className="label mt-3 cursor-pointer justify-start gap-2 p-0">
          <input
            type="checkbox"
            className="checkbox checkbox-sm"
            checked={checkboxChecked}
            onChange={(e) => setCheckboxChecked(e.target.checked)}
          />
          <span className="label-text text-base-content/75 text-sm">{props.checkboxLabel}</span>
        </label>
      ) : null}
      <div className="text-base-content/60 mt-3 text-xs">
        Esc cancels
        {defaultAction === "confirm" ? ", Enter confirms" : ", Enter cancels"}.
      </div>
    </Modal>
  );
}
