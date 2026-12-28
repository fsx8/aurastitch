/** The columns of the table of all photos: what they show, how they sort, and
 * which command a typed value becomes. */

import type { PanobellaProjectV1 } from "../../../app/types";
import { k } from "../../../i18n";
import { pathBaseName } from "../../../lib/paths";
import {
  formatExposureTime,
  gainToStops,
  normalizeBlendPriority,
} from "../../panels/ImageParametersPanel";
import type { PhotoAngles } from "../../renderer/PeEngine";
import { readNumber } from "../controls/LiveSlider";
import { kelvinOf, warmthOf } from "./photoLight";

type Photo = PanobellaProjectV1["images"][number];

export type TableRow = {
  photo: Photo;
  number: number;
  angles: PhotoAngles | null;
  /** "6000 × 4000", or "" until it is known. */
  size: string;
};

export type TableCommand = [command: string, args: Record<string, unknown>];

export type TableColumn = {
  id: string;
  /** Keys for `tr`. */
  title: string;
  hint?: string;
  /** What the column sorts by; null goes to the end. */
  value: (row: TableRow) => number | string | null;
  /** The text of a cell that is only read. */
  text?: (row: TableRow) => string;
  edit?: {
    digits: number;
    /** One command for each photo or one for all of them. */
    commands: (ids: number[], value: number) => TableCommand[];
  };
};

const light = (field: string, map: (value: number) => number): TableColumn["edit"] => ({
  digits: 0,
  commands: (ids, value) => [
    ["project_set_image_photometric", { image_ids: ids, [field]: map(value) }],
  ],
});
const within = (limit: number) => (value: number) => Math.min(limit, Math.max(-limit, value));
const angle = (axis: 0 | 1 | 2, field: string, limit: number): Partial<TableColumn> => ({
  value: ({ angles }) => angles?.[axis] ?? null,
  edit: {
    digits: 2,
    commands: (ids, value) =>
      ids.map((id) => ["project_set_image_pose", { image_id: id, [field]: within(limit)(value) }]),
  },
});
const group = (id: string, title: string, pick: (photo: Photo) => string | null | undefined) => ({
  id,
  title,
  value: ({ photo }: TableRow) => pick(photo) || null,
  text: ({ photo }: TableRow) => pick(photo) ?? "",
});

export const COLUMNS: readonly TableColumn[] = [
  {
    id: "name",
    title: k("Name"),
    value: ({ photo }) => pathBaseName(photo.image.path),
  },
  {
    id: "size",
    title: k("Size"),
    value: ({ size }) => {
      const [width, height] = size.split("×").map(Number);
      return width && height ? width * height : null;
    },
    text: ({ size }) => size.replace("×", " × "),
  },
  {
    id: "yaw",
    title: k("Turn"),
    hint: k("To the left and right (yaw)"),
    ...angle(0, "yaw_deg", 180),
  } as TableColumn,
  {
    id: "pitch",
    title: k("Up and down"),
    hint: k("Up and down (pitch)"),
    ...angle(1, "pitch_deg", 90),
  } as TableColumn,
  {
    id: "roll",
    title: k("Rotate"),
    hint: k("Around its middle (roll)"),
    ...angle(2, "roll_deg", 180),
  } as TableColumn,
  {
    id: "time",
    title: k("Shutter"),
    value: ({ photo }) => photo.exif?.exposure_time ?? null,
    text: ({ photo }) => {
      const time = formatExposureTime(photo.exif?.exposure_time);
      return time ? `${time} s` : "";
    },
  },
  {
    id: "aperture",
    title: k("Aperture"),
    value: ({ photo }) => photo.exif?.f_number ?? null,
    text: ({ photo }) => (photo.exif?.f_number ? `f/${photo.exif.f_number}` : ""),
  },
  {
    id: "iso",
    title: k("ISO"),
    value: ({ photo }) => photo.exif?.iso ?? null,
    text: ({ photo }) => String(photo.exif?.iso ?? ""),
  },
  {
    id: "ev",
    title: k("EV"),
    hint: k("How bright the photo was taken, for brackets"),
    value: ({ photo }) => photo.exposure_value ?? 0,
    edit: { ...light("exposure_value", within(20))!, digits: 2 },
  },
  {
    id: "exposure",
    title: k("Exposure"),
    hint: k("Brightness set by hand, in EV; empty: matched automatically"),
    value: ({ photo }) => gainToStops(photo.exposure_gain_rgb),
    edit: { ...light("exposure_offset_stops", within(8))!, digits: 2 },
  },
  {
    id: "warmth",
    title: k("Warmth"),
    hint: k("White balance of this photo; one step is 50 K"),
    value: ({ photo }) => warmthOf(photo.wb_kelvin_offset ?? 0),
    edit: { ...light("kelvin_offset", (value) => kelvinOf(within(90)(value)))!, digits: 1 },
  },
  {
    id: "tint",
    title: k("Tint"),
    hint: k("White balance of this photo: above 0 greener, below 0 pinker"),
    value: ({ photo }) => photo.wb_tint_offset ?? 0,
    edit: { ...light("tint_offset", within(1))!, digits: 3 },
  },
  {
    id: "priority",
    title: k("Priority"),
    hint: k("The higher number gets more of an overlap while seams are off; 100 is neutral"),
    value: ({ photo }) => photo.blend_priority ?? 100,
    edit: light("blend_priority", normalizeBlendPriority),
  },
  group("lens", k("Lens group"), (photo) => photo.lens_group_id),
  group("exposure-group", k("Exposure group"), (photo) => photo.exposure_group_id),
  group("wb-group", k("White balance group"), (photo) => photo.wb_group_id),
  group("bracket", k("Bracket"), (photo) => photo.bracket_id),
];

export type TableSort = { column: string; down: boolean } | null;

/** Rows in the order of a column. Rows without a value stand at the end, equal
 * ones keep the order of the panorama. */
export function sortRows(rows: TableRow[], sort: TableSort, language: string): TableRow[] {
  const column = sort && COLUMNS.find((entry) => entry.id === sort.column);
  if (!column) return rows;
  const sign = sort.down ? -1 : 1;
  return rows
    .map((row) => ({ row, value: column.value(row) }))
    .sort((a, b) => {
      if (a.value === null || b.value === null) {
        return Number(a.value === null) - Number(b.value === null);
      }
      if (typeof a.value === "number" && typeof b.value === "number") {
        return sign * (a.value - b.value);
      }
      return sign * String(a.value).localeCompare(String(b.value), language, { numeric: true });
    })
    .map(({ row }) => row);
}

/** The commands for a typed text, or null when it is no number or no change.
 * A photo of the selection takes the whole selection with it. */
export function editCommands(
  column: TableColumn,
  row: TableRow,
  text: string,
  selected: readonly number[],
): TableCommand[] | null {
  const typed = readNumber(text);
  if (!column.edit || typed === null) return null;
  const ids = selected.includes(row.photo.id) ? [...selected] : [row.photo.id];
  const shown = column.value(row);
  if (ids.length === 1 && typeof shown === "number") {
    if (Math.abs(shown - typed) < 0.5 * 10 ** -column.edit.digits) return null;
  }
  return column.edit.commands(ids, typed);
}

/** A free name for photos that share something. */
export function newGroupName(used: Array<string | null | undefined>): string {
  let number = 1;
  while (used.includes(`group ${number}`)) number += 1;
  return `group ${number}`;
}
