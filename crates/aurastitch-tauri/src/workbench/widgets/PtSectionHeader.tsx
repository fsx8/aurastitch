import React from "react";

/** Panel sub-section header (caption band on --pt-bg-panel-header). */
export function PtSectionHeader(props: {
  title: string;
  level?: 2 | 3;
  actions?: React.ReactNode;
  titleClassName?: string;
}) {
  const Level = props.level === 3 ? "h3" : "h2";
  return (
    <div className="pt-section-header">
      <Level className={props.titleClassName}>{props.title}</Level>
      {props.actions ? <div className="flex items-center gap-2">{props.actions}</div> : null}
    </div>
  );
}
