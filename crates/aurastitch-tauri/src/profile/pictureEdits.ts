/**
 * Seams and masks for the painted photo set (`pictureScenario.ts`). Somebody
 * walks along the coast and stands at another place in every photo, so a spot
 * really differs from photo to photo. Marks and masks are kept by the name of
 * their file, as in the project, so undo brings the old ones back.
 */

import type { ProjectStateResponse } from "../app/types";
import { photosAt, pixelInPhoto } from "../workbench/picture/seams/spot";
import type { Scene } from "../workbench/renderer/core/Scene";
import type { Vec3 } from "../workbench/renderer/math/projections";
import type { MutableProfileData } from "./types";

type Args = Record<string, unknown>;
type Project = ProjectStateResponse["project"];
type Dab = { x: number; y: number };
type Area = { x: number; y: number; w: number; h: number };
type SeamMark = { id: number; erase: boolean; radius: number; dabs: Dab[] };
type MaskStep =
  | {
      kind: "stroke";
      radius: number;
      channel: number;
      value: number;
      hardness: number;
      dabs: Dab[];
    }
  | { kind: "fill"; channel: number; value: number }
  | { kind: "invert" }
  | { kind: "file"; png: string };

const NO_PHOTO = 65535;
const SEAM_COLUMNS = 420;
const MASK = { width: 750, height: 500 };
const CROP_PX = 160;

/** The person in photo `index`, who looks along `forward`: a colour for this
 * direction, or null beside the person. */
export function walker(dir: Vec3, forward: Vec3, index: number): Vec3 | null {
  const turn = Math.atan2(dir[0], dir[2]) - Math.atan2(forward[0], forward[2]) - 0.24;
  const up = Math.atan2(dir[1], Math.hypot(dir[0], dir[2])) + 0.045 + (index % 2) * 0.012;
  const x = turn / 0.026;
  const y = up / 0.026;
  const shade = 1 - Math.max(0, x) * 0.35;
  const tint = (r: number, g: number, b: number): Vec3 => [r * shade, g * shade, b * shade];
  if (Math.hypot(x, (y - 2.55) * 0.92) < 0.42) {
    return y > 2.72 ? tint(58, 42, 32) : tint(214, 168, 138);
  }
  if (y > 0.35 && y < 2.15 && Math.abs(x) < 0.52 + (2.15 - y) * 0.07) {
    return [tint(196, 58, 44), tint(232, 186, 60), tint(238, 238, 232)][index % 3];
  }
  if (y > -1.7 && y <= 0.35 && Math.abs(Math.abs(x) - 0.27) < 0.23) return tint(44, 56, 78);
  return null;
}

export function createPictureEdits(args: {
  data: MutableProfileData;
  sceneOf: (project: Project) => Scene;
  /** The direction of a base pixel. */
  directionOf: (project: Project) => (x: number, y: number) => Vec3;
  paint: (
    width: number,
    height: number,
    direction: (x: number, y: number) => Vec3 | null,
    photo: (x: number, y: number) => number,
  ) => string;
  /** Milliseconds that reading the photos takes. */
  delay: number;
}) {
  const { data } = args;
  const seams = new Map<string, SeamMark[]>();
  const masks = new Map<string, MaskStep[]>();
  let copied: MaskStep[] | null = null;
  let names = 0;

  const commit = (project: Partial<Project>) => {
    const { undo } = data.state;
    data.state = {
      ...data.state,
      dirty: true,
      undo: { ...undo, undo_len: undo.undo_len + 1 },
      project: { ...data.state.project, ...project },
    };
    return data.state;
  };
  const cropOf = ({ editor }: Project) =>
    editor.crop_rect ?? { x: 0, y: 0, width: editor.output_width, height: editor.output_height };
  const marksOf = (project: Project) => seams.get(project.seam_constraints?.layer.path ?? "") ?? [];

  let solved: { key: string; map: { width: number; height: number; labels: number[] } } | null =
    null;
  /** Which photo is used where: the one that looks there most directly. */
  const seamMap = (project: Project) => {
    if (project.photometric.seam !== "on" || !project.camera_solution) return null;
    const crop = cropOf(project);
    const key = JSON.stringify([
      crop,
      project.editor,
      project.seam_constraints?.layer.path,
      project.images.map((image) => image.enabled),
    ]);
    if (solved?.key === key) return solved.map;
    const scene = args.sceneOf(project);
    const photos = scene.drawable();
    const width = SEAM_COLUMNS;
    const height = Math.max(1, Math.round((width * crop.height) / crop.width));
    const labels: number[] = [];
    const marks = marksOf(project);
    for (let row = 0; row < height; row += 1) {
      for (let column = 0; column < width; column += 1) {
        const x = crop.x + ((column + 0.5) / width) * crop.width - 0.5;
        const y = crop.y + ((row + 0.5) / height) * crop.height - 0.5;
        let best = NO_PHOTO;
        let least = Infinity;
        const wave =
          Math.sin(row * 0.11) * 0.02 +
          Math.sin(row * 0.031 + 2) * 0.03 +
          Math.sin(column * 0.06) * 0.02;
        for (const photo of photos) {
          const at = pixelInPhoto(scene, photo, x, y);
          if (!at) continue;
          const far = Math.hypot(at[0] / photo.imgW - 0.5 + wave, at[1] / photo.imgH - 0.5 + wave);
          if (far < least) {
            least = far;
            best = photo.id;
          }
        }
        for (const mark of marks) {
          if (!mark.dabs.some((dab) => Math.hypot(dab.x - x, dab.y - y) <= mark.radius)) continue;
          const photo = scene.getImage(mark.id);
          if (photo && !mark.erase && pixelInPhoto(scene, photo, x, y)) best = mark.id;
        }
        labels.push(best);
      }
    }
    solved = { key, map: { width, height, labels } };
    return solved.map;
  };

  const photoAt = (project: Project) => {
    const map = seamMap(project);
    const crop = cropOf(project);
    return (x: number, y: number): number => {
      if (!map) return NO_PHOTO;
      const column = Math.floor(((x - crop.x) / crop.width) * map.width);
      const row = Math.floor(((y - crop.y) / crop.height) * map.height);
      return map.labels[row * map.width + column] ?? NO_PHOTO;
    };
  };

  const spotPhotos = (project: Project, { x, y, radius }: Args) => {
    const at = { x: Number(x), y: Number(y) };
    const size = Number(radius);
    const scene = args.sceneOf(project);
    const ids = photosAt(scene, { points: [at] }, size);
    const direction = args.directionOf(project);
    const step = (2.5 * size) / CROP_PX;
    const place = (value: number, from: number) => from + (value - CROP_PX / 2) * step;
    const pictures = ids.map((id) =>
      args.paint(
        CROP_PX,
        CROP_PX,
        (px, py) => {
          const photo = scene.getImage(id)!;
          const [bx, by] = [place(px, at.x), place(py, at.y)];
          return pixelInPhoto(scene, photo, bx, by) ? direction(bx, by) : null;
        },
        () => id,
      ),
    );
    const owner = photoAt(project)(at.x, at.y);
    return {
      current: owner === NO_PHOTO ? null : owner,
      image_ids: ids,
      pngs_base64: pictures,
    };
  };

  /** Red and green as 0 to 255, like the raster of a mask. */
  const rasterOf = async (steps: MaskStep[]) => {
    const { width, height } = MASK;
    let channels = [0, 1].map(() => new Float32Array(width * height));
    for (const step of steps) {
      if (step.kind === "fill") channels[step.channel].fill(step.value);
      else if (step.kind === "invert") channels[0] = channels[0].map((value) => 255 - value);
      else if (step.kind === "file") channels = await readPng(step.png);
      else {
        const scale = width / 6000;
        const reach = Math.max(1, step.radius * scale);
        const target = channels[step.channel];
        for (const dab of step.dabs) {
          const [cx, cy] = [dab.x * scale, dab.y * scale];
          for (
            let y = Math.max(0, Math.floor(cy - reach));
            y < Math.min(height, cy + reach);
            y += 1
          ) {
            for (
              let x = Math.max(0, Math.floor(cx - reach));
              x < Math.min(width, cx + reach);
              x += 1
            ) {
              const far = Math.hypot(x + 0.5 - cx, y + 0.5 - cy) / reach;
              if (far > 1) continue;
              const alpha =
                far <= step.hardness ? 1 : (1 - far) / Math.max(0.001, 1 - step.hardness);
              const at = y * width + x;
              target[at] += (step.value - target[at]) * alpha;
            }
          }
        }
      }
    }
    return channels;
  };
  const pngOfMask = async (steps: MaskStep[]): Promise<string> => {
    const [red, green] = await rasterOf(steps);
    const canvas = document.createElement("canvas");
    canvas.width = MASK.width;
    canvas.height = MASK.height;
    const context = canvas.getContext("2d")!;
    const image = context.createImageData(MASK.width, MASK.height);
    for (let i = 0; i < red.length; i += 1) {
      image.data.set([red[i], green[i], 0, Math.max(red[i], green[i])], i * 4);
    }
    context.putImageData(image, 0, 0);
    return canvas.toDataURL("image/png").split(",")[1];
  };
  const maskSteps = (id: number) =>
    masks.get(data.state.project.masks?.[String(id)]?.path ?? "") ?? [];
  const setMask = (id: number, steps: MaskStep[] | null) => {
    const next = { ...data.state.project.masks };
    if (steps) {
      const path = `assets/mask-${(names += 1)}.png`;
      masks.set(path, steps);
      next[String(id)] = { path };
    } else delete next[String(id)];
    return commit({ masks: next });
  };

  const areasOf = (id: number): Area[] =>
    data.state.project.control_point_assistant.exclusion_rects?.[id] ?? [];
  const setAreas = (id: number, areas: Area[]) => {
    const points = data.state.project.control_point_assistant;
    return commit({
      control_point_assistant: {
        ...points,
        exclusion_rects: { ...points.exclusion_rects, [id]: areas },
      },
    });
  };
  /** Covers about the person in a photo. */
  const suggested = (id: number): MaskStep => {
    const upper = id * 2 < data.state.project.images.length;
    const top = upper ? 2950 : 700;
    return {
      kind: "stroke",
      radius: 230,
      channel: 0,
      value: 255,
      hardness: 0.7,
      dabs: [0, 150, 300, 450].map((down) => ({ x: 4350, y: top + down })),
    };
  };

  const run = (cmd: string, given: Args): unknown => {
    const { project } = data.state;
    const id = Number(given.image_id ?? 0);
    const dabs = (given.dabs ?? []) as Dab[];
    switch (cmd) {
      case "seam_spot_candidates":
        return args.delay > 0
          ? new Promise((resolve) => {
              window.setTimeout(() => resolve(spotPhotos(project, given)), args.delay);
            })
          : spotPhotos(project, given);
      case "seam_constraint_apply_stroke": {
        const path = `assets/seams-${(names += 1)}.png`;
        const mark = { id, erase: given.erase === true, radius: Number(given.radius), dabs };
        seams.set(path, [...marksOf(project), mark]);
        const [w, h] = [Number(given.canvas_width), Number(given.canvas_height)];
        const scale = Math.min(1, Math.sqrt(16e6 / (w * h)));
        const [width, height] = [Math.floor(w * scale), Math.floor(h * scale)];
        return commit({
          seam_constraints: { canvas_width: width, canvas_height: height, layer: { path } },
        });
      }
      case "seam_constraint_clear":
        return commit({ seam_constraints: null });
      case "seam_constraint_get_overlay": {
        const { output_width: width, output_height: height } = project.editor;
        const canvas = document.createElement("canvas");
        canvas.width = 1000;
        canvas.height = Math.round((1000 * height) / width);
        const context = canvas.getContext("2d")!;
        context.scale(1000 / width, 1000 / width);
        for (const mark of marksOf(project)) {
          context.globalCompositeOperation = mark.erase ? "destination-out" : "source-over";
          context.fillStyle = `rgb(${40 + mark.id * 30} 160 200)`;
          for (const dab of mark.dabs) {
            context.beginPath();
            context.arc(dab.x, dab.y, mark.radius, 0, 7);
            context.fill();
          }
        }
        return { png_base64: canvas.toDataURL("image/png").split(",")[1], width, height };
      }
      case "mask_get_overlay":
        return pngOfMask(maskSteps(id)).then((png_base64) => ({
          png_base64,
          width: 6000,
          height: 4000,
        }));
      case "mask_draw_brush_stroke":
        return setMask(id, [
          ...maskSteps(id),
          {
            kind: "stroke",
            radius: Number(given.radius),
            channel: Number(given.channel),
            value: Number(given.value),
            hardness: Number(given.hardness),
            dabs,
          },
        ]);
      case "mask_fill":
        return setMask(id, [
          ...maskSteps(id),
          { kind: "fill", channel: Number(given.channel), value: Number(given.value) },
        ]);
      case "mask_invert_exclude":
        return setMask(id, [...maskSteps(id), { kind: "invert" }]);
      case "mask_clear":
        return setMask(id, null);
      case "mask_copy":
        copied = maskSteps(Number(given.source_image_id));
        return data.state;
      case "mask_paste":
        return setMask(id, copied ?? []);
      case "mask_load_png": {
        const png = data.dialogs.files.get(String(given.path));
        if (!png) throw new Error("no such file");
        data.dialogs.loadedMasks.push({ image_id: id, path: String(given.path) });
        return setMask(id, [{ kind: "file", png }]);
      }
      case "mask_save_png":
        return pngOfMask(maskSteps(id)).then((png) => {
          const path = String(given.out_path);
          data.dialogs.files.set(path, png);
          data.dialogs.savedMasks.push({ image_id: id, out_path: path, png_base64: png });
          return { path, width: 0, height: 0 };
        });
      case "project_set_cp_exclusion_rects":
        return setAreas(id, given.rects as Area[]);
      case "project_clear_cp_exclusion_rects":
        return setAreas(id, []);
      case "project_remove_cp_exclusion_rect":
        return setAreas(
          id,
          areasOf(id).filter((_, index) => index !== Number(given.idx)),
        );
      case "mask_suggest_semantic_plugin_ids":
        return [];
      case "mask_suggest_deghost_exclude_get_overlay":
        return pngOfMask([suggested(id)]).then((png_base64) => ({
          png_base64,
          width: 6000,
          height: 4000,
          mask_present: true,
        }));
      case "mask_suggest_apply":
        return setMask(id, [
          ...(given.apply_mode === "replace" ? [] : maskSteps(id)),
          suggested(id),
        ]);
      default:
        return undefined;
    }
  };

  return { run, seamMap, photoAt };
}

async function readPng(png: string): Promise<Float32Array<ArrayBuffer>[]> {
  const image = new Image();
  image.src = `data:image/png;base64,${png}`;
  await image.decode();
  const canvas = document.createElement("canvas");
  canvas.width = MASK.width;
  canvas.height = MASK.height;
  const context = canvas.getContext("2d")!;
  context.drawImage(image, 0, 0, MASK.width, MASK.height);
  const { data } = context.getImageData(0, 0, MASK.width, MASK.height);
  const channels = [0, 1].map(() => new Float32Array(MASK.width * MASK.height));
  for (let i = 0; i < channels[0].length; i += 1) {
    channels[0][i] = data[i * 4 + 3] ? data[i * 4] : 0;
    channels[1][i] = data[i * 4 + 3] ? data[i * 4 + 1] : 0;
  }
  return channels;
}
