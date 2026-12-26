/**
 * User preference backing the "don't show again" checkbox on the
 * remove-frames confirmation dialog. Stored in localStorage (app-wide, not
 * per project): removing frames is the same destructive action regardless of
 * which project it happens in.
 */
const STORAGE_KEY = "aurastitch.removeImages.confirmSuppressed";

export function isRemoveImagesConfirmSuppressed(): boolean {
  try {
    return localStorage.getItem(STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

export function setRemoveImagesConfirmSuppressed(suppressed: boolean): void {
  try {
    if (suppressed) {
      localStorage.setItem(STORAGE_KEY, "1");
    } else {
      localStorage.removeItem(STORAGE_KEY);
    }
  } catch {
    // Storage unavailable (private mode etc.): the dialog simply keeps
    // showing, which is the safe default.
  }
}
