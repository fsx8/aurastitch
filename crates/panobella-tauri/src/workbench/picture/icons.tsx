/** Icons of the Picture window: 20 x 20 grid, one line width, no fills. */

import type React from "react";
import { PtIcon } from "../icons";

export type PictureIconProps = { size?: number; className?: string };

function icon(path: React.ReactNode, defaultSize = 18) {
  return function PictureIcon({ size = defaultSize, className }: PictureIconProps) {
    return (
      <PtIcon size={size} className={className}>
        {path}
      </PtIcon>
    );
  };
}

export const UndoIcon = icon(
  <>
    <path d="M7 4 3.5 7.5 7 11" />
    <path d="M4 7.5h7.5a4.5 4.5 0 0 1 0 9H8" />
  </>,
);
export const RedoIcon = icon(
  <>
    <path d="m13 4 3.5 3.5L13 11" />
    <path d="M16 7.5H8.5a4.5 4.5 0 0 0 0 9H12" />
  </>,
);
export const ChevronIcon = icon(<path d="m7.5 5 5 5-5 5" />, 15);
export const BackIcon = icon(<path d="m12.5 5-5 5 5 5" />);
export const PlusIcon = icon(<path d="M10 4v12M4 10h12" />);
export const CloseIcon = icon(<path d="m5.5 5.5 9 9M14.5 5.5l-9 9" />, 15);
export const CheckIcon = icon(<path d="m4.5 10.5 3.5 3.5 7.5-8" />, 14);
export const WarnIcon = icon(<path d="M10 5v6M10 14.4v.1" />, 14);
export const EyeIcon = icon(
  <>
    <path d="M2.5 10S5.5 5 10 5s7.5 5 7.5 5-3 5-7.5 5S2.5 10 2.5 10Z" />
    <circle cx="10" cy="10" r="2" />
  </>,
  16,
);
export const EyeOffIcon = icon(
  <>
    <path d="M2.5 10S5.5 5 10 5s7.5 5 7.5 5-3 5-7.5 5S2.5 10 2.5 10Z" />
    <path d="m4.5 16 11-12" />
  </>,
  16,
);
export const FolderIcon = icon(
  <path d="M2.5 5.5a1 1 0 0 1 1-1H8l1.6 2h6.9a1 1 0 0 1 1 1V15a1 1 0 0 1-1 1h-13a1 1 0 0 1-1-1z" />,
  15,
);
export const FrameIcon = icon(
  <>
    <path d="M5.5 2.5v12h12" />
    <path d="M2.5 5.5h12v12" />
  </>,
);
export const PhotosIcon = icon(
  <>
    <rect x="2.5" y="5.5" width="11" height="9" rx="1" />
    <path d="M6 3h10a1.5 1.5 0 0 1 1.5 1.5V12" />
  </>,
);
export const PointsIcon = icon(
  <>
    <circle cx="5" cy="14.5" r="2" />
    <circle cx="15" cy="5.5" r="2" />
    <path d="m6.5 13 7-6" />
  </>,
);
export const SeamsIcon = icon(
  <>
    <path d="M10 2.5c-3 3 3 4.5 0 7.5s3 4.5 0 7.5" />
    <path d="M3 4v12M17 4v12" />
  </>,
);
export const MasksIcon = icon(
  <>
    <path d="M3 17c0-2.5 1.5-3 3-3 1 0 2 .8 2 2s-1 1.5-2 1.5z" />
    <path d="M7.5 13.5 16 4l1 1-8.5 9.5" />
  </>,
);
export const ToneIcon = icon(
  <>
    <circle cx="10" cy="10" r="3" />
    <path d="M10 3v1.5M10 15.5V17M3 10h1.5M15.5 10H17M5.1 5.1l1 1M13.9 13.9l1 1M5.1 14.9l1-1M13.9 6.1l1-1" />
  </>,
);
export const LensIcon = icon(
  <>
    <circle cx="10" cy="10" r="7" />
    <circle cx="10" cy="10" r="3" />
  </>,
);
