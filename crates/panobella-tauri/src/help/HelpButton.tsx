import React from "react";
import { useTr } from "../i18n";

export function HelpButton(props: { onClick: () => void; label?: string }) {
  const tr = useTr();
  return (
    <button
      aria-label={props.label ?? tr("Help")}
      onClick={props.onClick}
      className="btn btn-circle btn-sm btn-outline"
    >
      ?
    </button>
  );
}
