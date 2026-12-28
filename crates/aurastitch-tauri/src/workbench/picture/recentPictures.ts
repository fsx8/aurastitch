/** Small pictures of the last projects for the start screen. They are kept on
 * this computer, outside the projects. */

const KEY = "aurastitch.recentPictures.v1";
const KEEP = 8;

export type RecentPicture = { path: string; url: string; photos: number };

function read(): RecentPicture[] {
  try {
    const list: unknown = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(list)
      ? list.filter(
          (entry: Partial<RecentPicture> | null): entry is RecentPicture =>
            typeof entry?.path === "string" &&
            typeof entry.url === "string" &&
            entry.url.startsWith("data:image/") &&
            typeof entry.photos === "number",
        )
      : [];
  } catch {
    return [];
  }
}

export function recentPicture(path: string): RecentPicture | null {
  return read().find((entry) => entry.path === path) ?? null;
}

export function rememberPicture(picture: RecentPicture): void {
  const list = [picture, ...read().filter((entry) => entry.path !== picture.path)].slice(0, KEEP);
  try {
    localStorage.setItem(KEY, JSON.stringify(list));
  } catch {
    // Without room the start screen shows names only.
  }
}
