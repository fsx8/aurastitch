import React from "react";
import { cn } from "../../lib/ui";

/**
 * Icon set.
 *
 * Every glyph below is an original SVG. All glyphs share the `PtIcon` wrapper:
 * 20x20 grid, 1.5px strokes (scaled for smaller sizes), round joins,
 * `currentColor`, no fills except where noted.
 *
 * States (via CSS on the parent control): default 85% opacity, hover 100%,
 * active = `--pt-active-mark` glyph on the `--pt-selection-soft` tile, disabled 40%,
 * focus = `--pt-focus-ring` outline (see theme.css).
 */

export type PtIconProps = {
  /** Rendered box size in px; strokes scale proportionally (1.5px at 20). */
  size?: number;
  className?: string;
};

export function PtIcon(props: { size: number; className?: string; children: React.ReactNode }) {
  const stroke = (1.5 * props.size) / 20;
  return (
    <svg
      aria-hidden="true"
      focusable="false"
      width={props.size}
      height={props.size}
      viewBox="0 0 20 20"
      fill="none"
      stroke="currentColor"
      strokeWidth={stroke}
      strokeLinecap="round"
      strokeLinejoin="round"
      className={cn("pt-icon shrink-0", props.className)}
    >
      {props.children}
    </svg>
  );
}

type GlyphProps = PtIconProps;

/* ----- Main-window toolbar ----- */

export function ToolbarNewIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <rect x="4" y="2.5" width="12" height="15" rx="1" />
      <path d="M10 6.5v7M6.5 10h7" />
    </PtIcon>
  );
}

export function ToolbarOpenIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M2.5 5.5A1 1 0 0 1 3.5 4.5H8l1.6 2H16.5a1 1 0 0 1 1 1V9" />
      <path d="M2.5 5.5V15a1 1 0 0 0 1 1H14l3.5-6.5H5.5L2.5 15Z" />
    </PtIcon>
  );
}

export function ToolbarSaveIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M10 2.5v8M6.8 7.7 10 10.9l3.2-3.2" />
      <path d="M2.5 12v3.5a1 1 0 0 0 1 1h13a1 1 0 0 0 1-1V12" />
    </PtIcon>
  );
}

export function ToolbarSaveAsIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M8.5 3.5v7M5.8 8.2 8.5 10.9l2.7-2.7" />
      <path d="M2 12v3.5a1 1 0 0 0 1 1h9" />
      <path d="m12 16.5.9-2.6 4-4a1.1 1.1 0 0 1 1.6 1.6l-4 4-2.5 1Z" />
    </PtIcon>
  );
}

export function ToolbarUndoIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M7.5 4.5 4 8l3.5 3.5" />
      <path d="M4 8h7.5a4.5 4.5 0 0 1 0 9H8" />
    </PtIcon>
  );
}

export function ToolbarRedoIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M12.5 4.5 16 8l-3.5 3.5" />
      <path d="M16 8H8.5a4.5 4.5 0 0 0 0 9H12" />
    </PtIcon>
  );
}

export function ToolbarSettingsIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <circle cx="10" cy="10" r="2.6" />
      <path d="M10 2.8v2.2M10 15v2.2M17.2 10H15M5 10H2.8M15 5l-1.6 1.6M6.6 13.4 5 15M15 15l-1.6-1.6M6.6 6.6 5 5" />
    </PtIcon>
  );
}

function magnifier(extra: React.ReactNode, props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <circle cx="9" cy="9" r="5.5" />
      <path d="m13.2 13.2 4.3 4.3" />
      {extra}
    </PtIcon>
  );
}

export function ToolbarZoomInIcon(props: GlyphProps) {
  return magnifier(
    <>
      <path d="M9 6.5v5M6.5 9h5" />
    </>,
    props
  );
}

export function ToolbarZoomOutIcon(props: GlyphProps) {
  return magnifier(<path d="M6.5 9h5" />, props);
}

export function ToolbarRerunRewindIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M5 4v12" />
      <path d="M15.5 5.2v9.6L7.5 10Z" />
    </PtIcon>
  );
}

export function ToolbarRerunPlayIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M5.5 4.5 15.5 10l-10 5.5Z" />
    </PtIcon>
  );
}

export function ToolbarPanoramaEditorIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M2.5 4.5c5 1.8 10 1.8 15 0v11c-5-1.8-10-1.8-15 0Z" />
      <path d="M7.3 5.7v8.6M12.7 5.7v8.6" />
    </PtIcon>
  );
}

export function ToolbarViewThumbsIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <rect x="3" y="3" width="6" height="6" rx="0.8" />
      <rect x="11" y="3" width="6" height="6" rx="0.8" />
      <rect x="3" y="11" width="6" height="6" rx="0.8" />
      <rect x="11" y="11" width="6" height="6" rx="0.8" />
    </PtIcon>
  );
}

export function ToolbarViewListIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M3 5h14M3 10h14M3 15h14" />
    </PtIcon>
  );
}

export function ToolbarOpenExternalIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M8 4.5H4.5a1 1 0 0 0-1 1v10a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1V12" />
      <path d="M11.5 3.5h5v5" />
      <path d="m16.5 3.5-7 7" />
    </PtIcon>
  );
}

export function ToolbarHelpIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M7.6 7.2A2.5 2.5 0 1 1 10 10.4v1.4" />
      <path d="M10 14.6v.2" />
    </PtIcon>
  );
}

/** Fetch a picture or a view again. */
export function RefreshIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M16.5 10a6.5 6.5 0 1 1-2-4.7" />
      <path d="M16.8 2.5V6h-3.5" />
    </PtIcon>
  );
}

/** Read the photo files from disk again. */
export function ReloadFilesIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M11.5 2.5h-6a1 1 0 0 0-1 1v13a1 1 0 0 0 1 1h9a1 1 0 0 0 1-1v-10Z" />
      <path d="M10 7.5v6M7.5 11.2l2.5 2.5 2.5-2.5" />
    </PtIcon>
  );
}

/** Remove or clear. */
export function TrashIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M3.5 5.5h13M8 5.5V3.5h4v2" />
      <path d="m5 5.5.8 11h8.4l.8-11M8.5 8.5v5M11.5 8.5v5" />
    </PtIcon>
  );
}

/** Edit by hand. */
export function PencilIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="m3.5 16.5.9-3.6L13.7 3.6a1.6 1.6 0 0 1 2.3 0l.4.4a1.6 1.6 0 0 1 0 2.3L7.1 15.6Z" />
      <path d="m12 5.3 2.7 2.7" />
    </PtIcon>
  );
}

/** Landscape frame. */
export function LandscapeIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <rect x="3" y="6" width="14" height="8" rx="1" />
    </PtIcon>
  );
}

/** Portrait frame. */
export function PortraitIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <rect x="6" y="3" width="8" height="14" rx="1" />
    </PtIcon>
  );
}

/** Add a point. */
export function CrosshairIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <circle cx="10" cy="10" r="4.5" />
      <path d="M10 2.5v5M10 12.5v5M2.5 10h5M12.5 10h5" />
    </PtIcon>
  );
}

/** Suggest or favor. */
export function StarIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="m10 3 2.1 4.4 4.9.7-3.5 3.4.8 4.8L10 14l-4.3 2.3.8-4.8L3 8.1l4.9-.7Z" />
    </PtIcon>
  );
}

/** Keep things linked. */
export function LinkIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <path d="M8.5 11.5a3 3 0 0 0 4.3 0l2.7-2.7a3 3 0 0 0-4.3-4.3l-1 1" />
      <path d="M11.5 8.5a3 3 0 0 0-4.3 0l-2.7 2.7a3 3 0 0 0 4.3 4.3l1-1" />
    </PtIcon>
  );
}

/** Cut away. */
export function ScissorsIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <circle cx="5.5" cy="5.5" r="2.3" />
      <circle cx="5.5" cy="14.5" r="2.3" />
      <path d="M7.4 6.8 17 14.5M7.4 13.2 17 5.5" />
    </PtIcon>
  );
}

/** Contrast. The right half is filled by design. */
export function ContrastIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <circle cx="10" cy="10" r="6.5" />
      <path d="M10 3.5a6.5 6.5 0 0 1 0 13Z" fill="currentColor" stroke="none" />
    </PtIcon>
  );
}

/** Brightness. */
export function SunIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <circle cx="10" cy="10" r="3.2" />
      <path d="M10 2.5v2M10 15.5v2M2.5 10h2M15.5 10h2M4.7 4.7l1.4 1.4M13.9 13.9l1.4 1.4M15.3 4.7l-1.4 1.4M6.1 13.9l-1.4 1.4" />
    </PtIcon>
  );
}

/** Stop a run. */
export function StopIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 20} className={props.className}>
      <rect x="5" y="5" width="10" height="10" rx="1.5" />
    </PtIcon>
  );
}

/* ----- Sidebar panels ----- */

export function SidebarAssistantIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <path d="m2.5 5.2 1.6 1.6 2.9-3M2.5 11.6l1.6 1.6 2.9-3" />
      <path d="M10 5.5h7M10 12h7M10 17h4.5" />
      <path d="M3.2 17h2.6" />
    </PtIcon>
  );
}

export function SidebarSourceImagesIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <rect x="5.5" y="2.5" width="12" height="9" rx="1" />
      <path d="M2.5 6.5v8a1 1 0 0 0 1 1H13" />
      <path d="m8 9 2-2 2.5 2.5L14.5 7" />
    </PtIcon>
  );
}

export function SidebarLensSettingsIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <circle cx="10" cy="10" r="7.5" />
      <path d="M10 2.5 13.5 8.5M16.5 6.3h-7M16.5 13.8 13 7.7M10 17.5 6.5 11.5M3.5 13.7h7M3.5 6.2 7 12.3" />
    </PtIcon>
  );
}

export function SidebarCropIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <path d="M5.5 2.5v10a1 1 0 0 0 1 1h10" />
      <path d="M2.5 5.5h10a1 1 0 0 1 1 1v10" />
    </PtIcon>
  );
}

export function SidebarMaskIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <path d="M10 2.5c3.6 0 6.5 2.6 6.5 6 0 3.9-3.2 5.6-4.6 8-.5.9-1 1.4-1.9 1.4s-1.4-.5-1.9-1.4c-1.4-2.4-4.6-4.1-4.6-8 0-3.4 2.9-6 6.5-6Z" />
      <circle cx="10" cy="8" r="2.4" />
    </PtIcon>
  );
}

export function SidebarImageParametersIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <rect x="2.5" y="3.5" width="14" height="12" rx="1" />
      <path d="M2.5 7.5h14M2.5 11.5h14M9.5 3.5v12" />
    </PtIcon>
  );
}

export function SidebarControlPointsIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <circle cx="5" cy="14" r="2.4" />
      <circle cx="14.5" cy="5" r="2.4" />
      <path d="M6.8 12.2 12.7 6.3" />
    </PtIcon>
  );
}

export function SidebarOptimizerIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <path d="M2.5 6h15M2.5 13h15" />
      <circle cx="12.5" cy="6" r="1.9" fill="currentColor" stroke="none" />
      <circle cx="6.5" cy="13" r="1.9" fill="currentColor" stroke="none" />
    </PtIcon>
  );
}

export function SidebarExposureIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <circle cx="9" cy="10" r="4" />
      <path d="M9 6a4 4 0 0 1 0 8Z" fill="currentColor" stroke="none" />
      <path d="M9 2.8v1.4M9 15.8v1.4M1.8 10h1.4M14.8 10h1.4M4 5 5 6M13 14l1 1M14 5l-1 1M5 14l-1 1" />
    </PtIcon>
  );
}

export function SidebarProjectSettingsIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <path d="M4 15.5V3a1 1 0 0 1 1-1h6l4 4v9.5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1Z" />
      <circle cx="9.5" cy="11" r="1.7" />
      <path d="M9.5 7.6v1M9.5 13.4v1M12.9 11h-1M7.1 11h-1" />
    </PtIcon>
  );
}

export function SidebarPreviewIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <path d="M1.8 10S4.5 4.8 9.5 4.8 17.2 10 17.2 10 14.5 15.2 9.5 15.2 1.8 10 1.8 10Z" />
      <circle cx="9.5" cy="10" r="2.3" />
    </PtIcon>
  );
}

export function SidebarMetadataIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <path d="m10.6 2.5 6 6a1.4 1.4 0 0 1 0 2L10 17.1a1.4 1.4 0 0 1-2 0l-6-6V4a1.5 1.5 0 0 1 1.5-1.5Z" />
      <circle cx="6.2" cy="6.2" r="1.2" />
    </PtIcon>
  );
}

export function SidebarCreatePanoramaIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={props.className}>
      <path d="M2.5 3c5 1.7 10 1.7 15 0v9.5M2.5 3v9.5c1.3-.4 2.5-.7 3.8-.9M17.5 12.5c-1.3-.4-2.5-.7-3.8-.9" />
      <path d="M10 8.5v9M7 14.6l3 3 3-3" />
    </PtIcon>
  );
}

/* ----- Dialog / chrome glyphs ----- */

export function DlgCloseIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 14} className={props.className}>
      <path d="m4 4 12 12M16 4 4 16" />
    </PtIcon>
  );
}

/** Attention badge of the alert: an exclamation mark in a rounded triangle. */
export function AlertBadgeIcon(props: GlyphProps) {
  return (
    <PtIcon size={props.size ?? 18} className={cn("pt-alert-badge", props.className)}>
      <path d="M8.7 3.2 2.4 14.3a1.5 1.5 0 0 0 1.3 2.2h12.6a1.5 1.5 0 0 0 1.3-2.2L11.3 3.2a1.5 1.5 0 0 0-2.6 0Z" />
      <path d="M10 7.5v4M10 13.9v.1" />
    </PtIcon>
  );
}

/** Small "ⓘ" info affordance (explanatory hover). Filled by design. */
export function InfoDotIcon(props: GlyphProps) {
  return (
    <svg
      aria-hidden="true"
      focusable="false"
      width={props.size ?? 13}
      height={props.size ?? 13}
      viewBox="0 0 20 20"
      className={cn("pt-icon shrink-0", props.className)}
    >
      <circle
        cx="10"
        cy="10"
        r="8.2"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.6"
      />
      <circle cx="10" cy="6.4" r="1.1" fill="currentColor" />
      <path
        d="M10 9.4v5"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
    </svg>
  );
}
