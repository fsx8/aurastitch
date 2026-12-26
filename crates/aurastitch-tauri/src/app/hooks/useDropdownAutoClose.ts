import React from "react";

const DROPDOWN_SELECTOR =
  'details.dropdown[open], details.as-editor-dropdown[open]';

/**
 * Close behavior for the native `<details class="dropdown">` menus (daisyUI)
 * used across the workspaces:
 * - clicking anywhere outside an open menu closes it,
 * - Escape closes the menu holding keyboard focus (or all open menus),
 * - opening one menu closes the others, so panels never stack.
 *
 * Only elements carrying the `dropdown` / `as-editor-dropdown` classes are
 * managed — plain `<details>` disclosures (frame inventory, support
 * sections, recovery points) keep their default collapse behavior.
 *
 * `toggle` does not bubble, but capture-phase document listeners still
 * receive it while it travels down, which is how opening menus are observed.
 */
export function useDropdownAutoClose() {
  React.useEffect(() => {
    const openDropdowns = () =>
      Array.from(document.querySelectorAll<HTMLDetailsElement>(DROPDOWN_SELECTOR));

    const onDocumentClick = (event: MouseEvent) => {
      const target = event.target;
      if (!(target instanceof Element)) return;
      for (const details of openDropdowns()) {
        if (!details.contains(target)) {
          details.removeAttribute("open");
        }
      }
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      const open = openDropdowns();
      if (open.length === 0) return;
      const focused = open.find((details) => details.contains(document.activeElement));
      if (focused) {
        focused.removeAttribute("open");
      } else {
        for (const details of open) details.removeAttribute("open");
      }
    };

    const onToggle = (event: Event) => {
      if (!(event.target instanceof HTMLDetailsElement)) return;
      const details = event.target;
      if (!details.open) return;
      const managed =
        details.classList.contains("dropdown") || details.classList.contains("as-editor-dropdown");
      if (!managed) return;
      for (const other of openDropdowns()) {
        if (other !== details) other.removeAttribute("open");
      }
    };

    document.addEventListener("click", onDocumentClick, true);
    document.addEventListener("keydown", onKeyDown, true);
    document.addEventListener("toggle", onToggle, true);
    return () => {
      document.removeEventListener("click", onDocumentClick, true);
      document.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("toggle", onToggle, true);
    };
  }, []);
}
