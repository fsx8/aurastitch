import React from "react";
import type { I18nVars } from "../../../i18n";

export function SourceImagesFiltersBar(props: {
  tr: (key: string, vars?: I18nVars) => string;
  total: number;
  shown: number;
  text: string;
  missing: boolean;
  overrides: boolean;
  dbMatched: boolean;
  onTextChange: (value: string) => void;
  onMissingChange: (checked: boolean) => void;
  onOverridesChange: (checked: boolean) => void;
  onDbMatchedChange: (checked: boolean) => void;
}) {
  return (
    <div className="my-2 flex flex-wrap items-center gap-2.5">
      <input
        className="input input-bordered min-w-56 flex-1"
        value={props.text}
        onChange={(event) => props.onTextChange(event.target.value)}
        placeholder={props.tr("Filter images (path, camera, lens, group)")}
      />
      <label className="text-base-content/70 flex items-center gap-1.5 text-xs">
        <input
          type="checkbox"
          checked={props.missing}
          onChange={(event) => props.onMissingChange(event.target.checked)}
        />
        {props.tr("Missing metadata")}
      </label>
      <label className="text-base-content/70 flex items-center gap-1.5 text-xs">
        <input
          type="checkbox"
          checked={props.overrides}
          onChange={(event) => props.onOverridesChange(event.target.checked)}
        />
        {props.tr("Overridden")}
      </label>
      <label className="text-base-content/70 flex items-center gap-1.5 text-xs">
        <input
          type="checkbox"
          checked={props.dbMatched}
          onChange={(event) => props.onDbMatchedChange(event.target.checked)}
        />
        {props.tr("DB matched")}
      </label>
      <div className="text-base-content/60 text-xs">
        {props.tr("Showing {n} / {total}", { n: props.shown, total: props.total })}
      </div>
    </div>
  );
}
