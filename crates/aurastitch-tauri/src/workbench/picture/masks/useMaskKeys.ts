import React from "react";
import { brushSizes, maskKey, useMaskState } from "./maskState";

/** The keys R G E D F K L. They come before the commands of the app. */
export function useMaskKeys(size: { width: number; height: number } | null): void {
  React.useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.metaKey || event.ctrlKey || event.altKey || event.defaultPrevented) return;
      const target = event.target instanceof Element ? event.target : null;
      if (target?.closest("input:not([type=range], [type=checkbox]), select, textarea")) return;
      if (target?.closest(".pt-window") || document.querySelector('[aria-modal="true"]')) return;
      const change = maskKey(event.key, useMaskState.getState(), size && brushSizes(size));
      if (!change) return;
      useMaskState.getState().set(change);
      event.preventDefault();
      event.stopPropagation();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [size]);
}
