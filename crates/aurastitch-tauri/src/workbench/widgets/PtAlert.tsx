import React from "react";
import { cn } from "../../lib/ui";
import { AlertBadgeIcon, InfoDotIcon } from "../icons";

/**
 * Modal alert: an attention badge, a short title, a compact message, an
 * optional checkbox that skips it from then on, and a button row. Acknowledgement persistence lives with the caller (useWarningAck).
 */
export type PtAlertButton = {
  label: string;
  onClick: () => void;
  variant?: "default" | "primary";
  disabled?: boolean;
};

export function PtAlert(props: {
  open: boolean;
  kind?: "question" | "warning" | "info";
  title: string;
  message: string;
  buttons: PtAlertButton[];
  /** "Do not show again" row; persistence is the caller's concern. */
  dontShowAgain?: {
    checked: boolean;
    onChange: (checked: boolean) => void;
    label: string;
  };
  onClose?: () => void;
}) {
  if (!props.open) return null;

  const Badge = props.kind === "info" ? InfoDotIcon : AlertBadgeIcon;

  return (
    <div
      className="pt-alert-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) props.onClose?.();
      }}
    >
      <div
        role="alertdialog"
        aria-modal="true"
        aria-label={props.title}
        className={cn("pt-alert")}
      >
        <div className="pt-alert-title">
          <Badge size={18} />
          <span>{props.title}</span>
        </div>
        <div className="pt-alert-message">{props.message}</div>
        {props.dontShowAgain ? (
          <label className="pt-checkbox-row">
            <input
              type="checkbox"
              checked={props.dontShowAgain.checked}
              onChange={(event) => props.dontShowAgain?.onChange(event.target.checked)}
            />
            <span>{props.dontShowAgain.label}</span>
          </label>
        ) : null}
        <div className="pt-alert-buttons">
          {props.buttons.map((button) => (
            <button
              key={button.label}
              type="button"
              className={cn("pt-btn", button.variant === "primary" && "pt-btn-primary")}
              onClick={button.onClick}
              disabled={button.disabled}
            >
              {button.label}
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}
