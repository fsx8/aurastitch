/** All photos in one table over the stage: filter, sort, and edit one or many.
 * What else can be done with the selected ones stands in the column. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useI18n, useTr } from "../../../i18n";
import { pathBaseName } from "../../../lib/paths";
import { poseAngles } from "../../panels/ImageParametersPanel";
import { useMetadataFilters } from "../../panels/sourceImages/hooks/useMetadataFilters";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { Checkbox } from "../controls/Checkbox";
import { CloseIcon } from "../icons";
import { usePhotoThumb } from "../strip/usePhotoThumb";
import {
  COLUMNS,
  editCommands,
  sortRows,
  type TableColumn,
  type TableRow,
  type TableSort,
} from "./photoTable";
import { usePhotoSizes } from "./usePhotoSizes";
import "./photos.css";

export function AllPhotos(props: {
  projectState: ProjectStateResponse;
  selected: ReadonlySet<number>;
  commits: EditorCommits;
  onSelect: (ids: number[]) => void;
  onBeforeInclude: () => void;
  onClose: () => void;
}) {
  const tr = useTr();
  const { locale } = useI18n();
  const { selected, commits, onSelect } = props;
  const { project } = props.projectState;
  const { images } = project;
  const language = locale === "pseudo" ? "en" : locale;
  const [sort, setSort] = React.useState<TableSort>(null);
  const filters = useMetadataFilters(images, project.lens_group_camera_overrides ?? {});
  const sizes = usePhotoSizes(images);
  const filterRef = React.useRef<HTMLInputElement | null>(null);
  const bodyRef = React.useRef<HTMLTableSectionElement | null>(null);
  /** Where a selection with Shift starts. */
  const anchor = React.useRef<number | null>(null);
  React.useEffect(() => filterRef.current?.focus(), []);

  const rows = sortRows(
    filters.displayedImages.map((photo) => {
      const angles = photo.enabled ? poseAngles(project, photo.id) : null;
      return {
        photo,
        number: images.indexOf(photo) + 1,
        angles: angles && [angles.yaw, angles.pitch, angles.roll],
        size: sizes.get(photo.image.path) ?? "",
      } satisfies TableRow;
    }),
    sort,
    language,
  );
  const shown = rows.map((row) => row.photo.id);
  const ids = images.map((image) => image.id).filter((id) => selected.has(id));
  const chosen = shown.filter((id) => selected.has(id)).length;

  const choose = (id: number, range: boolean, add: boolean) => {
    const from = anchor.current === null ? -1 : shown.indexOf(anchor.current);
    if (range && from >= 0) {
      const to = shown.indexOf(id);
      const between = shown.slice(Math.min(from, to), Math.max(from, to) + 1);
      onSelect(add ? [...new Set([...selected, ...between])] : between);
      return;
    }
    anchor.current = id;
    if (!add) onSelect([id]);
    else onSelect(selected.has(id) ? ids.filter((other) => other !== id) : [...ids, id]);
  };

  // Up and down go through the cells of a column.
  React.useEffect(() => {
    const body = bodyRef.current;
    if (!body) return;
    const onKeyDown = (event: KeyboardEvent) => {
      const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
      const cell = event.target instanceof HTMLElement ? event.target.closest("td") : null;
      const line = cell?.parentElement;
      if (step === 0 || !cell || !line || event.altKey || event.metaKey || event.ctrlKey) return;
      const lines = [...body.children];
      const next = lines[lines.indexOf(line) + step]?.children[[...line.children].indexOf(cell)];
      event.preventDefault();
      next?.querySelector<HTMLElement>("input")?.focus();
    };
    body.addEventListener("keydown", onKeyDown);
    return () => body.removeEventListener("keydown", onKeyDown);
  }, []);

  const chips: Array<[string, boolean, (on: boolean) => void]> = [
    [tr("Camera data missing"), filters.metaFilterMissing, filters.setMetaFilterMissing],
    [tr("Camera data changed"), filters.metaFilterOverrides, filters.setMetaFilterOverrides],
    [tr("In the lens database"), filters.metaFilterDbMatched, filters.setMetaFilterDbMatched],
  ];

  return (
    <section className="pw-all" aria-label={tr("All photos")}>
      <header>
        <h2>{tr("All photos")}</h2>
        <input
          ref={filterRef}
          type="search"
          className="pw-input"
          aria-label={tr("Find photos")}
          placeholder={tr("Name, camera or lens")}
          value={filters.metaFilterText}
          onChange={(event) => filters.setMetaFilterText(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key === "Escape" && !filters.metaFilterText) props.onClose();
          }}
        />
        <div className="pw-chips">
          {chips.map(([label, on, set]) => (
            <button key={label} type="button" aria-pressed={on} onClick={() => set(!on)}>
              {label}
            </button>
          ))}
        </div>
        <span className="pw-grow" />
        <small role="status">
          {rows.length === images.length
            ? tr("{count} photos", { count: rows.length })
            : tr("{done} of {total}", { done: rows.length, total: images.length })}
        </small>
        <button
          type="button"
          className="pw-icon"
          aria-label={tr("Close the table")}
          title={tr("Close the table")}
          onClick={props.onClose}
        >
          <CloseIcon />
        </button>
      </header>
      <div className="pw-all-scroll">
        <table>
          <thead>
            <tr>
              <th scope="col">
                <Checkbox
                  checked={chosen === 0 ? false : chosen === rows.length ? true : null}
                  label={tr("Select all photos of the table")}
                  hideLabel
                  onChange={(on) => onSelect(on ? shown : [])}
                />
              </th>
              <th scope="col">{tr("Photo")}</th>
              <th scope="col">{tr("In use")}</th>
              {COLUMNS.map((column) => (
                <SortHead key={column.id} column={column} sort={sort} onSort={setSort} />
              ))}
            </tr>
          </thead>
          <tbody ref={bodyRef}>
            {rows.map((row) => (
              <Line
                key={row.photo.image.path}
                row={row}
                language={language}
                selected={selected.has(row.photo.id)}
                onChoose={(range, add) => choose(row.photo.id, range, add)}
                onInclude={(enabled) => {
                  props.onBeforeInclude();
                  void commits.run("project_set_images_enabled", {
                    image_ids: selected.has(row.photo.id) ? ids : [row.photo.id],
                    enabled,
                  });
                }}
                onEdit={(column, text) => {
                  // Photos without a position cannot be turned.
                  const able =
                    column.id in { yaw: 1, pitch: 1, roll: 1 }
                      ? ids.filter((id) => poseAngles(project, id) !== null)
                      : ids;
                  const commands = editCommands(column, row, text, able);
                  if (commands) void commits.batch(commands);
                  return commands !== null;
                }}
              />
            ))}
          </tbody>
        </table>
        {rows.length === 0 ? <p className="pw-hint">{tr("No photo fits the filter.")}</p> : null}
      </div>
    </section>
  );
}

function SortHead(props: {
  column: TableColumn;
  sort: TableSort;
  onSort: (sort: TableSort) => void;
}) {
  const tr = useTr();
  const { column, sort, onSort } = props;
  const on = sort?.column === column.id;
  const next: TableSort = !on
    ? { column: column.id, down: false }
    : sort.down
      ? null
      : { column: column.id, down: true };
  return (
    <th
      scope="col"
      data-column={column.id}
      data-number={column.edit ? "" : undefined}
      aria-sort={on ? (sort.down ? "descending" : "ascending") : "none"}
    >
      <button
        type="button"
        title={column.hint ? tr(column.hint) : undefined}
        onClick={() => onSort(next)}
      >
        {tr(column.title)}
        <i aria-hidden="true">{on ? (sort.down ? "\u2193" : "\u2191") : ""}</i>
      </button>
    </th>
  );
}

function Line(props: {
  row: TableRow;
  language: string;
  selected: boolean;
  onChoose: (range: boolean, add: boolean) => void;
  onInclude: (enabled: boolean) => void;
  onEdit: (column: TableColumn, text: string) => boolean;
}) {
  const tr = useTr();
  const { row, language, selected } = props;
  const { photo, number } = row;
  const url = usePhotoThumb({ id: photo.id, path: photo.image.path });
  const label = tr("Photo {number}", { number });
  return (
    <tr
      data-selected={selected ? "" : undefined}
      data-off={photo.enabled ? undefined : ""}
      onClick={(event) => {
        if (event.target instanceof Element && event.target.closest("input, label, button")) return;
        props.onChoose(event.shiftKey, event.metaKey || event.ctrlKey);
      }}
    >
      <td>
        <Checkbox
          checked={selected}
          label={tr("Select photo {number}", { number })}
          hideLabel
          onChange={() => props.onChoose(false, true)}
        />
      </td>
      <td>
        <span className="pw-cell-photo">
          {url ? <img src={url} alt="" draggable={false} /> : null}
          <span className="pw-badge">{number}</span>
        </span>
      </td>
      <td>
        <Checkbox
          checked={photo.enabled}
          label={tr("Use photo {number}", { number })}
          hideLabel
          onChange={props.onInclude}
        />
      </td>
      {COLUMNS.map((column) =>
        column.id === "name" ? (
          <th key={column.id} scope="row" data-column="name" title={photo.image.path}>
            {pathBaseName(photo.image.path)}
            {photo.unplaced ? <small>{tr("not connected")}</small> : null}
          </th>
        ) : column.edit ? (
          <td key={column.id} data-number="">
            <NumberCell
              label={`${tr(column.title)}, ${label}`}
              text={numberText(column, row, language)}
              disabled={column.id in { yaw: 1, pitch: 1, roll: 1 } && row.angles === null}
              onEdit={(text) => props.onEdit(column, text)}
            />
          </td>
        ) : (
          <td key={column.id}>{column.text?.(row)}</td>
        ),
      )}
    </tr>
  );
}

function numberText(column: TableColumn, row: TableRow, language: string): string {
  const value = column.value(row);
  if (typeof value !== "number" || !column.edit) return "";
  const rounded = Number(value.toFixed(column.edit.digits)) || 0;
  return rounded
    .toLocaleString(language, { maximumFractionDigits: column.edit.digits, useGrouping: false })
    .replace("-", "\u2212");
}

/** A number that can be typed over. Enter and leaving the cell store it. */
function NumberCell(props: {
  label: string;
  text: string;
  disabled: boolean;
  onEdit: (text: string) => boolean;
}) {
  const ref = React.useRef<HTMLInputElement | null>(null);
  const { text } = props;
  React.useEffect(() => {
    if (ref.current && document.activeElement !== ref.current) ref.current.value = text;
  }, [text]);
  const store = (field: HTMLInputElement) => {
    if (field.value === text || !props.onEdit(field.value)) field.value = text;
  };
  return (
    <input
      ref={ref}
      type="text"
      inputMode="decimal"
      className="pw-number"
      aria-label={props.label}
      defaultValue={text}
      disabled={props.disabled}
      onFocus={(event) => event.currentTarget.select()}
      onBlur={(event) => store(event.currentTarget)}
      onKeyDown={(event) => {
        // The field keeps the focus, so that the arrow keys go on from here.
        if (event.key === "Enter") store(event.currentTarget);
        else if (event.key === "Escape") event.currentTarget.value = text;
        else return;
        event.stopPropagation();
        event.currentTarget.select();
      }}
    />
  );
}
