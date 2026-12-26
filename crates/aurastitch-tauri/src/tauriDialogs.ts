import { appInvoke } from "./runtime";

export type DialogFilter = { name: string; extensions: string[] };

export async function pickOpenFile(opts: {
  title: string;
  multiple?: boolean;
  filters?: DialogFilter[];
}): Promise<string[]> {
  return (
    (await appInvoke<string[]>("dialog_open_files", {
      title: opts.title,
      multiple: !!opts.multiple,
      filters: opts.filters ?? null,
    }).catch(() => [])) ??
    []
  );
}

export async function pickSaveFile(opts: {
  title: string;
  defaultPath?: string;
  filters?: DialogFilter[];
}): Promise<string | null> {
  return await appInvoke<string | null>("dialog_save_file", {
    title: opts.title,
    default_path: opts.defaultPath ?? null,
    filters: opts.filters ?? null,
  }).catch(() => null);
}

export async function pickOpenFolder(opts: {
  title: string;
  defaultPath?: string;
}): Promise<string | null> {
  return await appInvoke<string | null>("dialog_open_folder", {
    title: opts.title,
    default_path: opts.defaultPath ?? null,
  }).catch(() => null);
}
