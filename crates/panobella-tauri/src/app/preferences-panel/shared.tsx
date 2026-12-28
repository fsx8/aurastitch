import type { TranslateFn } from "../../i18n";
import type { PreferencesV1 } from "../types";

export type PreferenceSource = "default" | "managed" | "user" | null | undefined;
export type PreferenceSources = Record<string, Exclude<PreferenceSource, null | undefined>>;
export type UpdatePreferences = (updater: (prev: PreferencesV1) => PreferencesV1) => void;

export function PreferenceSourceBadge(props: { source: PreferenceSource; tr: TranslateFn }) {
  if (props.source !== "managed") return null;
  return (
    <span
      className="border-warning/30 bg-warning/10 text-warning ml-2 rounded-full border px-1.5 py-0.5 text-[10px] font-bold"
      title={props.tr("Managed preference")}
    >
      {props.tr("Managed")}
    </span>
  );
}
