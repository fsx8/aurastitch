/**
 * Display basename for a stored image path, handling BOTH POSIX and Windows
 * separators (review smalls 4a: `split("/")` alone rendered full Windows
 * paths — the backend hands out whatever the OS produced at add time).
 * Same normalization the Batch Builder table rows use.
 */
export function pathBaseName(path: string): string {
  return path.replace(/\\/g, "/").split("/").pop() ?? path;
}
