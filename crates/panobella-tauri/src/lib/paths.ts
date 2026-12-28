/**
 * Display basename for a stored image path, handling BOTH POSIX and Windows
 * separators (review smalls 4a: `split("/")` alone rendered full Windows
 * paths — the backend hands out whatever the OS produced at add time).
 * Same normalization the Batch Builder table rows use.
 */
export function pathBaseName(path: string): string {
  return path.replace(/\\/g, "/").split("/").pop() ?? path;
}

/** The folder of a stored path, with the separators it came with. */
export function pathDirName(path: string): string {
  const end = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return path.slice(0, Math.max(end, 0));
}

/**
 * The project files the open dialogs offer. New projects are saved as
 * `.panobella`: Finder cannot tie the double ending `.panobella.json` to an
 * app. `.aurastitch` is the old name's ending (ADR-0066).
 */
export const PROJECT_FILTER = {
  name: "Panobella project",
  extensions: ["panobella", "json", "aurastitch"],
};
export const NEW_PROJECT_NAME = "panorama.panobella";

/** A project's file name without its ending. */
export function projectName(path: string): string {
  return pathBaseName(path)
    .replace(/\.json$/i, "")
    .replace(/\.(panobella|aurastitch)(-project)?$/i, "");
}

/** The path of another file in the folder of `path`. */
export function besideFile(path: string, name: string): string {
  const dir = pathDirName(path);
  return path.slice(0, dir ? dir.length + 1 : path.search(/[^/\\]/)) + name;
}
