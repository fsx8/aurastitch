import React from "react";

/** Marks `rootRef` while the pointer was used last. The cursor of a mode has
 * the focus after a click too, so that keys go on from there; it only shows
 * the focus, and only takes Space, when keys were used. */
export function useLastInput(rootRef: React.RefObject<HTMLElement | null>): void {
  React.useEffect(() => {
    const root = rootRef.current;
    const byPointer = () => root?.setAttribute("data-by", "pointer");
    const byKey = (event: KeyboardEvent) => {
      if (/^(Tab|Enter|Arrow)/.test(event.key)) root?.removeAttribute("data-by");
    };
    root?.addEventListener("pointerdown", byPointer, true);
    window.addEventListener("keydown", byKey, true);
    return () => {
      root?.removeEventListener("pointerdown", byPointer, true);
      window.removeEventListener("keydown", byKey, true);
    };
  }, [rootRef]);
}
