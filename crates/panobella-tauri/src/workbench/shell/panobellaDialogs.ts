/**
 * Tools ▸ Panobella dialog registry: the seven Panobella tool/dialog-level
 * surfaces live as modal dialogs hosted by their menu entries — no top-level
 * workspace remains. The open flags are `AppStoreState.panobellaDialogsOpen` (keyed
 * by these ids).
 */
export type PanobellaDialogId =
  | "job_history"
  | "diagnostics"
  | "external_tools"
  | "hooks"
  | "plugins_adapters"
  | "cache"
  | "fix_output_metadata";

export const PANOBELLA_DIALOG_IDS: PanobellaDialogId[] = [
  "job_history",
  "diagnostics",
  "external_tools",
  "hooks",
  "plugins_adapters",
  "cache",
  "fix_output_metadata",
];

export function isPanobellaDialogId(value: string): value is PanobellaDialogId {
  return (PANOBELLA_DIALOG_IDS as string[]).includes(value);
}

/** Fixed (non-persisted) frames in the floating PtWindow layer. */
export const PANOBELLA_DIALOG_FRAMES: Record<
  PanobellaDialogId,
  { x: number; y: number; width: number; height: number }
> = {
  job_history: { x: 140, y: 80, width: 640, height: 480 },
  diagnostics: { x: 160, y: 90, width: 680, height: 500 },
  external_tools: { x: 180, y: 100, width: 620, height: 470 },
  hooks: { x: 200, y: 110, width: 620, height: 470 },
  plugins_adapters: { x: 220, y: 120, width: 620, height: 470 },
  cache: { x: 240, y: 130, width: 560, height: 430 },
  fix_output_metadata: { x: 200, y: 90, width: 660, height: 520 },
};
