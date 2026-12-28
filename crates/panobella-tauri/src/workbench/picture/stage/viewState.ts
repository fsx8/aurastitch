/** What the stage shows besides the panorama. It changes neither the project
 * nor an export. */

import { create } from "zustand";

export const useViewState = create<{
  /** The borders of all photos. */
  borders: boolean;
  notes: boolean;
  /** Paths of photos that are not drawn. */
  hidden: ReadonlySet<string>;
  toggleHidden: (path: string) => void;
}>((set) => ({
  borders: false,
  notes: false,
  hidden: new Set(),
  toggleHidden: (path) =>
    set((state) => {
      const hidden = new Set(state.hidden);
      if (!hidden.delete(path)) hidden.add(path);
      return { hidden };
    }),
}));
