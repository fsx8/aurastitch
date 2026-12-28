import React from "react";
import { useAppStore } from "../../../app/store";
import type { ProjectStateResponse } from "../../../app/types";
import { useMaskState } from "./maskState";

type Photo = ProjectStateResponse["project"]["images"][number];

/** The photo whose mask is painted: the one chosen in the strip, or else the
 * one that was painted last. While Masks is open the strip always shows it. */
export function useMaskedPhoto(photos: Photo[], open: boolean): Photo | null {
  const selected = useAppStore((state) => state.selectedImageIds);
  const setSelected = useAppStore((state) => state.setSelectedImageIds);
  const last = useMaskState((state) => state.photo);
  const photo =
    photos.find((entry) => selected.has(entry.id)) ??
    photos.find((entry) => entry.id === last) ??
    photos[0] ??
    null;
  const id = photo?.id ?? null;
  React.useEffect(() => {
    if (!open || id === null) return;
    if (last !== id) useMaskState.getState().set({ photo: id });
    if (!selected.has(id)) setSelected(new Set([id]));
  }, [id, last, open, selected, setSelected]);
  return photo;
}
