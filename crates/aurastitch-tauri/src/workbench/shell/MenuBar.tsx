import React from "react";
import { cn } from "../../lib/ui";
import { MENU_TREE, isMenuSeparator, type PtMenuEntry, type PtMenuItem } from "./menuTree";

/**
 * In-window menu bar rendered from the shared MENU_TREE. This is the
 * browser-harness equivalent of the native Tauri menu bar (which the desktop
 * runtime builds in app_runtime.rs); both route command ids through the same
 * command system. Entries without a backing yet render disabled with a
 * tooltip.
 */

const ROLE_TITLES: Record<string, string> = {
  "role:minimize": "Desktop window role",
  "role:zoom": "Desktop window role",
  "role:close": "Desktop window role",
};

function entryTitle(entry: PtMenuItem, isDisabled: boolean): string | undefined {
  if (entry.disabledEpic) return "Not available yet";
  if (isDisabled && entry.id.startsWith("role:") && ROLE_TITLES[entry.id]) {
    return ROLE_TITLES[entry.id];
  }
  return undefined;
}

function MenuEntryRow(props: {
  entry: PtMenuItem;
  disabled: boolean;
  isEntryDisabled: (entry: PtMenuItem) => boolean;
  formatAccel: (accel: string) => string;
  onRun: (entry: PtMenuItem) => void;
}) {
  const { entry } = props;
  const [submenuOpen, setSubmenuOpen] = React.useState(false);
  const disabled = props.disabled || (entry.items != null && entry.items.length === 0);

  const hasSubmenu = entry.items != null && entry.items.length > 0;
  const showSubmenu = hasSubmenu && submenuOpen && !disabled;

  return (
    <div
      className="relative"
      onMouseEnter={() => setSubmenuOpen(true)}
      onMouseLeave={() => setSubmenuOpen(false)}
    >
      <button
        type="button"
        className="pt-menu-row"
        disabled={disabled}
        title={entryTitle(entry, disabled)}
        aria-haspopup={hasSubmenu ? "menu" : undefined}
        aria-expanded={hasSubmenu ? submenuOpen : undefined}
        onClick={() => {
          if (hasSubmenu) {
            setSubmenuOpen((open) => !open);
            return;
          }
          props.onRun(entry);
        }}
        data-menu-id={entry.id}
      >
        <span>{entry.label}</span>
        {hasSubmenu ? (
          <span aria-hidden="true" className="pt-menu-accel">
            ▸
          </span>
        ) : entry.accel ? (
          <span className="pt-menu-accel">{props.formatAccel(entry.accel)}</span>
        ) : null}
      </button>
      {showSubmenu ? (
        <div className="pt-menu-popup" role="menu" aria-label={entry.label}>
          {entry.items!.map((child, index) => (
            <MenuPopupEntry key={index} {...props} entry={child} />
          ))}
        </div>
      ) : null}
    </div>
  );
}

function MenuPopupEntry(props: {
  entry: PtMenuEntry;
  disabled: boolean;
  isEntryDisabled: (entry: PtMenuItem) => boolean;
  formatAccel: (accel: string) => string;
  onRun: (entry: PtMenuItem) => void;
}) {
  if (isMenuSeparator(props.entry)) {
    return <div className="pt-menu-separator" aria-hidden="true" />;
  }
  // Nested entries are evaluated PER ENTRY: inheriting the parent's disabled
  // flag left container children permanently enabled (runCommand then
  // silently no-oped) and disabled-submenu children permanently dead.
  return (
    <MenuEntryRow
      entry={props.entry}
      disabled={props.isEntryDisabled(props.entry)}
      isEntryDisabled={props.isEntryDisabled}
      formatAccel={props.formatAccel}
      onRun={props.onRun}
    />
  );
}

export function PtMenuBar(props: {
  run: (commandId: string) => void;
  isEntryDisabled: (entry: PtMenuItem) => boolean;
  formatAccel: (accel: string) => string;
  className?: string;
}) {
  const [openMenu, setOpenMenu] = React.useState<string | null>(null);
  const rootRef = React.useRef<HTMLDivElement | null>(null);

  React.useEffect(() => {
    if (!openMenu) return;
    const onPointerDown = (event: PointerEvent) => {
      if (
        rootRef.current &&
        event.target instanceof Node &&
        !rootRef.current.contains(event.target)
      ) {
        setOpenMenu(null);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpenMenu(null);
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [openMenu]);

  return (
    <div ref={rootRef} className={cn("pt-menubar", props.className)} role="menubar">
      {MENU_TREE.map((menu) => (
        <div key={menu.id} className="relative flex items-stretch">
          <button
            type="button"
            className={cn("pt-menubar-item", openMenu === menu.id && "pt-menubar-item-open")}
            aria-haspopup="menu"
            aria-expanded={openMenu === menu.id}
            onClick={() => setOpenMenu((current) => (current === menu.id ? null : menu.id))}
          >
            {menu.label}
          </button>
          {openMenu === menu.id ? (
            <div className="pt-menu-popup" role="menu" aria-label={menu.label}>
              {menu.items.map((entry, index) =>
                isMenuSeparator(entry) ? (
                  <div key={index} className="pt-menu-separator" aria-hidden="true" />
                ) : (
                  <MenuEntryRow
                    key={index}
                    entry={entry}
                    disabled={props.isEntryDisabled(entry)}
                    isEntryDisabled={props.isEntryDisabled}
                    formatAccel={props.formatAccel}
                    onRun={(item) => {
                      setOpenMenu(null);
                      props.run(item.id);
                    }}
                  />
                ),
              )}
            </div>
          ) : null}
        </div>
      ))}
    </div>
  );
}
