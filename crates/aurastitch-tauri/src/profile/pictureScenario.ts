/**
 * A small photo set for the Picture window in the browser harness:
 * `?mode=browser-mock&window=picture`, with
 * - `scene=start|loose|aligning|finished|problem` (default `finished`);
 * - `view=` a mode (`frame`, `photos`, `points`, `seams`, `masks`) or a group
 *   (`export`, `colour`, …);
 * - `language=es|fr|…`;
 * - `photos=` how many photos there are (default 6);
 * - `people=1` puts a person into every photo, always at another place (also in
 *   the views `seams` and `masks`); `seams=off` starts without seams; `wait=`
 *   milliseconds that sharp pictures of a spot take;
 * - `loose=` which photos do not connect in `problem` (default `4`), and
 *   `reason=no_overlap|blurred`. The closer search finds no match for blurred
 *   ones. With `fail=1` no alignment works.
 *
 * The photos are painted from one imaginary landscape with real camera poses,
 * so they fit together like photos do, and the engine frame comes from the same
 * landscape through the same projection as the live picture.
 */

import { BACKEND_TEXTS } from "../app/jobTexts";
import type { JobSummary, ProjectStateResponse } from "../app/types";
import type { CameraPoseV1, UnplacedReason } from "../app/types/project";
import { rotationMatrixFromYawPitchRollDeg } from "../workbench/math/euler";
import { usePictureState } from "../workbench/picture/pictureState";
import { rememberPicture } from "../workbench/picture/recentPictures";
import { GROUPS, MODES } from "../workbench/picture/registry";
import { cleanCrop } from "../workbench/picture/stage/cleanCrop";
import { planProjection } from "../workbench/picture/stage/scenery";
import { Scene } from "../workbench/renderer/core/Scene";
import {
  applyProjectToScene,
  normalizeProjectionId,
  projectionWireValue,
} from "../workbench/renderer/interop";
import {
  type ProjectionId,
  type ProjectionSettings,
  type Vec3,
  worldDirForBaseOutput,
} from "../workbench/renderer/math/projections";
import { clone } from "./fixtures";
import { createPictureEdits, walker } from "./pictureEdits";
import type { MutableProfileData } from "./types";

const PHOTO = { width: 6000, height: 4000 };
const PREVIEW = { width: 750, height: 500 };
const FOCAL = PHOTO.width / 2 / Math.tan((29 * Math.PI) / 180);
const ALIGN_MS = 1800;

type Args = Record<string, unknown>;
export type MockDispatch = (cmd: string, args: unknown) => unknown;

const pathOf = (index: number) => `/profile/coast/DSC_${String(4120 + index).padStart(4, "0")}.jpg`;

/** Two rows of photos, or one for few of them. */
function poseOf(index: number, count: number): CameraPoseV1 {
  const rows = count >= 4 ? 2 : 1;
  const columns = Math.ceil(count / rows);
  const column = index % columns;
  const upper = rows === 2 && index < columns;
  const wobble = Math.sin(index * 12.9898) * 1.2;
  return {
    rotation: rotationMatrixFromYawPitchRollDeg(
      -(column - (columns - 1) / 2) * 31 + wobble,
      rows === 1 ? wobble : (upper ? -11 : 13) + wobble,
      wobble * 1.4,
    ),
    focal_length_px: FOCAL,
    lens: null,
    ca: null,
    translation: null,
  } as unknown as CameraPoseV1;
}

export function createPictureScenario(params: URLSearchParams, data: MutableProfileData) {
  const scene = params.get("scene") ?? "finished";
  const count = Math.min(180, Math.max(1, Number(params.get("photos") ?? 6)));
  const people = params.has("people") || /^(seams|masks)$/.test(params.get("view") ?? "");
  const loose = scene === "problem" ? (params.get("loose") ?? "4").split(",").map(Number) : [];
  const reason = (params.get("reason") ?? "few_points") as UnplacedReason;
  const searches = new Map<string, { id: number; until: number }>();
  const previews = new Map<string, string>();
  const past: ProjectStateResponse[] = [];
  const future: ProjectStateResponse[] = [];

  const photo = (index: number) => ({
    ...clone(data.state.project.images[index % data.state.project.images.length]),
    id: index,
    image: { path: pathOf(index) },
    enabled: true,
    exposure_gain_rgb: null,
  });
  const allPhotos = Array.from({ length: count }, (_, index) => photo(index));
  /** Matches between neighbours; a loose photo has none. */
  const points = {
    version: 1,
    points: allPhotos.flatMap(({ id }) =>
      [id + 1, id + Math.ceil(count / 2)]
        .filter((other) => other < count && !loose.includes(id + 1) && !loose.includes(other + 1))
        .flatMap((other) =>
          Array.from({ length: 24 + ((id * 7 + other * 5) % 19) }, (_, n) => ({
            id: `auto_${id}_${other}_${n}`,
            image_i: id,
            image_j: other,
            point_i: [3300 + ((n * 977) % 2500), 300 + ((n * 613) % 3300)],
            point_j: [200 + ((n * 977) % 2500), 300 + ((n * 613) % 3300)],
            enabled: true,
          })),
        ),
    ),
  };
  data.state = {
    ...data.state,
    project_path: scene === "finished" || scene === "problem" ? "/profile/Quiet coast.json" : null,
    dirty: false,
    undo: { can_undo: false, can_redo: false, undo_len: 0, redo_len: 0 },
    preferences: {
      ...data.state.preferences,
      picture_window: true,
      language: params.get("language") ?? "en",
    } as never,
    recent_projects: ["Quiet coast", "Evening hills", "Far islands", "Harbour morning"].map(
      (name) => `/profile/${name}.json`,
    ),
    project: {
      ...data.state.project,
      images: scene === "start" ? [] : allPhotos,
      camera_solution: null,
      control_point_assistant: {
        exclude_from_mask_red: false,
        mask_red_threshold: 128,
        exclusion_rects: {},
        missing_pairs_cap: 200,
        sensitivity_preset: "default",
        generator_plugin: null,
      },
      photometric: {
        ...data.state.project.photometric,
        wb_kelvin: 0,
        seam: params.get("seams") === "off" ? "off" : "on",
      },
      control_points: clone(points) as never,
      metadata_placement: { ...data.state.project.metadata_placement!, images: {} },
    },
  };
  data.jobs = [];
  data.dialogs.nextOpen = allPhotos.map((entry) => entry.image.path);

  /** What a finished alignment leaves in the project. */
  const align = () => {
    const { project } = data.state;
    const images = project.images.map((entry) =>
      loose.includes(indexOf(entry.image.path) + 1) && (entry.enabled || entry.unplaced)
        ? { ...entry, enabled: false, unplaced: reason }
        : entry,
    );
    const poses = Object.fromEntries(
      images
        .filter((entry) => entry.enabled)
        .map((entry) => [String(entry.id), poseOf(indexOf(entry.image.path), images.length)]),
    );
    const first = project.camera_solution === null;
    const solved = {
      ...project,
      images,
      camera_solution: {
        version: 1,
        poses,
        inputs_hash: "browser-mock-coast",
        mean_reprojection_error_px: 1.7,
        solver: "browser-mock",
      },
    };
    if (first) solved.editor = frameOf(solved);
    data.state = {
      ...data.state,
      project: solved,
      dirty: true,
      solution_stale: false,
      undo: { ...data.state.undo, undo_len: data.state.undo.undo_len + 1 },
    };
  };
  if (scene === "finished" || scene === "problem") {
    align();
    data.state = {
      ...data.state,
      dirty: false,
      undo: { can_undo: false, can_redo: false, undo_len: 0, redo_len: 0 },
    };
  }

  /** The closer search found the place of a loose photo. */
  const connect = (id: number) => {
    const { project, undo } = data.state;
    const images = project.images.map((entry) =>
      entry.id === id ? { ...entry, enabled: true, unplaced: null } : entry,
    );
    const place = poseOf(indexOf(images[id].image.path), images.length);
    const solution = project.camera_solution!;
    data.state = {
      ...data.state,
      dirty: true,
      undo: { ...undo, undo_len: undo.undo_len + 1 },
      project: {
        ...project,
        images,
        camera_solution: { ...solution, poses: { ...solution.poses, [String(id)]: place } },
      },
    };
  };

  const startAlign = (): string => {
    const job: JobSummary = {
      id: `coast-${Date.now()}-${data.jobs.length}`,
      kind: "align_images",
      status: "running",
      progress: 0,
      started_at: new Date().toISOString(),
      finished_at: null,
      message: "load_images",
    };
    data.jobs = [job, ...data.jobs];
    return job.id;
  };
  const advanceJobs = () => {
    data.jobs = data.jobs.map((job) => {
      if (job.kind !== "align_images" || job.status !== "running") return job;
      const past = (Date.now() - Date.parse(job.started_at ?? "")) / ALIGN_MS;
      const progress = scene === "aligning" ? Math.min(0.5, past) : Math.min(1, past);
      if (progress >= 1 && params.has("fail")) {
        return { ...job, status: "failed", message: `AS-ALIGN: ${BACKEND_TEXTS[0]}` };
      }
      if (progress >= 1) {
        align();
        return { ...job, status: "succeeded", progress: 1, message: "done" };
      }
      const photos = data.state.project.images.filter((entry) => entry.enabled).length;
      const message =
        scene === "aligning" || progress < 0.55
          ? `detect ${Math.max(1, Math.ceil(progress * photos))}/${photos}`
          : progress < 0.7
            ? "observations"
            : "bundle_adjust";
      return { ...job, progress, message };
    });
  };

  const edit = (change: Partial<ProjectStateResponse["project"]["editor"]>) => {
    const { project, undo } = data.state;
    data.state = {
      ...data.state,
      dirty: true,
      undo: { ...undo, undo_len: undo.undo_len + 1 },
      project: { ...project, editor: { ...project.editor, ...change } },
    };
    return clone(data.state);
  };

  const edits = createPictureEdits({
    data,
    sceneOf,
    directionOf,
    paint: (width, height, direction, photo) =>
      pngOf(paint(width, height, 0, direction, people ? { photo, count } : null)),
    delay: Number(params.get("wait") ?? 0),
  });

  const own = (cmd: string, args: Args): unknown => {
    switch (cmd) {
      case "load_image_preview_by_id": {
        const entry = data.state.project.images.find((image) => image.id === args.image_id);
        if (!entry) throw new Error("no such photo");
        const { path } = entry.image;
        let png = previews.get(path);
        if (!png) {
          png = paintPhoto(indexOf(path), count, people);
          previews.set(path, png);
        }
        return {
          png_base64: png,
          original_width: PHOTO.width,
          original_height: PHOTO.height,
          preview_width: PREVIEW.width,
          preview_height: PREVIEW.height,
        };
      }
      case "editor_get_render_extras":
        return { gains: null, seam: edits.seamMap(data.state.project) };
      case "editor_render_preview":
        return paintResult(data.state.project, count, people ? edits.photoAt : null);
      case "job_start_align":
        return startAlign();
      case "cp_list": {
        const wanted = [args.image_i, args.image_j].filter((id) => id != null).map(Number);
        const list = data.state.project.control_points?.points ?? [];
        return {
          solution_available: data.state.project.camera_solution !== null,
          points: list.flatMap((point, index) =>
            "image_i" in point && wanted.every((id) => id === point.image_i || id === point.image_j)
              ? [
                  {
                    ...clone(point),
                    index,
                    weight: point.weight ?? 1,
                    kind: "normal",
                    error_px: 0.6 + ((index * 37) % 23) / 10,
                  },
                ]
              : [],
          ),
        };
      }
      case "image_dimensions":
        return PHOTO;
      case "job_start_closer_search": {
        const id = `closer-${Date.now()}`;
        searches.set(id, { id: Number(args.image_id), until: Date.now() + ALIGN_MS });
        return id;
      }
      case "job_cancel":
        return searches.delete(String(args.job_id)) ? true : undefined;
      case "job_get": {
        const id = String(args.job_id);
        if (!id.startsWith("closer-")) return undefined;
        const search = searches.get(id);
        const running = search && Date.now() < search.until;
        const connected = reason !== "blurred";
        if (search && !running) {
          searches.delete(id);
          if (connected) connect(search.id);
        }
        return {
          job: { id, status: !search ? "canceled" : running ? "running" : "succeeded" },
          logs: [],
          result_json: JSON.stringify({ connected, points: connected ? 42 : 5, best_pair: 2 }),
        };
      }
      case "jobs_list":
        advanceJobs();
        return clone(data.jobs);
      // The general mock knows no projection commands.
      case "editor_set_projection":
        return edit({ projection: String(args.projection) });
      case "editor_set_rectilinear_hfov":
        return edit({ rectilinear_hfov_deg: Number(args.hfov_deg) });
      case "editor_set_projection_compression": {
        const field = `${String(args.projection).replace("transverse-", "")}_compression`;
        return edit({
          projection_settings: {
            ...data.state.project.editor.projection_settings,
            [field]: Number(args.compression),
          },
        });
      }
      case "project_undo":
      case "project_redo": {
        const [from, to] = cmd === "project_undo" ? [past, future] : [future, past];
        const next = from.pop();
        if (!next) throw new Error("nothing to undo");
        to.push(data.state);
        data.state = { ...next, dirty: true };
        return state();
      }
      default:
        return edits.run(cmd, args);
    }
  };
  /** The project as the app sees it, with the counts of the real history. */
  const state = () =>
    clone({
      ...data.state,
      undo: {
        can_undo: past.length > 0,
        can_redo: future.length > 0,
        undo_len: past.length,
        redo_len: future.length,
      },
    });

  const isProject = (value: unknown): value is ProjectStateResponse =>
    typeof value === "object" && value !== null && "project" in value && "undo" in value;

  return {
    /** Runs a command, with a history that really goes back and forth. */
    around: (dispatch: MockDispatch): MockDispatch => {
      return (cmd, rawArgs) => {
        const before = data.state;
        const answer = own(cmd, (rawArgs ?? {}) as Args) ?? dispatch(cmd, rawArgs);
        const step = cmd !== "project_undo" && cmd !== "project_redo";
        if (step && data.state.undo.undo_len > before.undo.undo_len) {
          past.push(before);
          future.length = 0;
        }
        return isProject(answer) ? state() : answer;
      };
    },
    /** Opens the wanted view and paints the start screen's pictures. */
    show() {
      const view = params.get("view") ?? "frame";
      const picture = usePictureState.getState();
      const mode = MODES.find((entry) => entry.id === view);
      if (mode) picture.setMode(mode.id);
      const group = Object.values(GROUPS).find((entry) => entry.id === view);
      if (group) picture.openGroup(group.id);
      (data.state.recent_projects ?? []).forEach((path, index) => {
        rememberPicture({ path, url: paintRecent(index), photos: [6, 4, 3, 9][index] });
      });
      if (scene === "aligning") startAlign();
    },
  };
}

function indexOf(path: string): number {
  return Math.max(0, Number(/(\d+)\.\w+$/.exec(path)?.[1] ?? 4120) - 4120);
}

/** The framing that the alignment chooses: flat, without empty edges. */
function frameOf(project: ProjectStateResponse["project"]): typeof project.editor {
  const scene = new Scene();
  const editor = {
    ...project.editor,
    projection: "cylindrical",
    output_width: Math.round(2 * Math.PI * FOCAL),
    output_height: 14000,
    crop_rect: null,
  } as typeof project.editor;
  applyProjectToScene(scene, { ...project, editor }, null, null);
  for (const image of scene.images) {
    image.imgW = PHOTO.width;
    image.imgH = PHOTO.height;
  }
  const plan = planProjection(scene, "rectilinear");
  return {
    ...editor,
    projection: projectionWireValue(plan.projection),
    output_width: plan.size.width,
    output_height: plan.size.height,
    rectilinear_hfov_deg: plan.hfovDeg ?? 90,
    crop_rect: cleanCrop(plan.scene) ?? plan.crop,
  } as typeof project.editor;
}

/* ----- The landscape ------------------------------------------------------ */

const mix = (a: number, b: number, t: number) => a + (b - a) * t;
const smooth = (a: number, b: number, x: number) => {
  const t = Math.min(1, Math.max(0, (x - a) / (b - a)));
  return t * t * (3 - 2 * t);
};

function lattice(x: number, y: number): number {
  const n = Math.sin(x * 127.1 + y * 311.7) * 43758.5453;
  return n - Math.floor(n);
}
function noise(x: number, y: number): number {
  const xi = Math.floor(x);
  const yi = Math.floor(y);
  const u = smooth(0, 1, x - xi);
  const v = smooth(0, 1, y - yi);
  return mix(
    mix(lattice(xi, yi), lattice(xi + 1, yi), u),
    mix(lattice(xi, yi + 1), lattice(xi + 1, yi + 1), u),
    v,
  );
}
const rough = (x: number, y: number) =>
  noise(x, y) * 0.55 + noise(x * 2.1, y * 2.1) * 0.28 + noise(x * 4.3, y * 4.3) * 0.17;

/** The colour (0 to 255) in a direction; `kind` gives other times and places. */
function landscape(dir: Vec3, kind: number, out: Uint8ClampedArray, at: number): void {
  const n = Math.hypot(dir[0], dir[1], dir[2]);
  const yaw = Math.atan2(dir[0], dir[2]) * 4 + kind * 31;
  const up = Math.asin(dir[1] / n) * 4;
  const warm = [0, 0.8, 0.3, 0.5][kind % 4];
  let r: number;
  let g: number;
  let b: number;
  const far = 0.16 + rough(yaw * 1.1 + 5, 1) * 0.42;
  const near = -0.12 + rough(yaw * 1.7 + 40, 2) * 0.36;
  const shore = -1.2 - rough(yaw * 1.3 + 90, 3) * 0.7;
  if (up > Math.max(far, near)) {
    const cloud = smooth(0.52, 0.78, rough(yaw * 0.9, up * 2.6 + 9)) * 0.75;
    const t = smooth(0, 2.4, up);
    r = mix(mix(204, 74, t) + warm * 42, 238, cloud);
    g = mix(mix(216, 124, t) - warm * 8, 238, cloud);
    b = mix(mix(222, 176, t) - warm * 54, 240, cloud);
  } else if (up > near) {
    const t = rough(yaw * 7, up * 9);
    r = 104 + t * 30 + warm * 34;
    g = 124 + t * 28;
    b = 142 + t * 22 - warm * 20;
  } else if (up > -0.05 || up > near - 0.08) {
    const t = rough(yaw * 13, up * 22);
    r = 46 + t * 56 + warm * 18;
    g = 66 + t * 52;
    b = 50 + t * 34;
  } else if (up > shore) {
    const wave = rough(yaw * 3 + up * 2, -14 / (up - 0.16));
    const depth = smooth(-0.05, -1.7, up);
    const foam = smooth(0.12, 0, up - shore) * smooth(0.35, 0.6, rough(yaw * 14, up * 14));
    r = mix(mix(122, 34, depth) + wave * 34 + warm * 26, 236, foam);
    g = mix(mix(152, 84, depth) + wave * 34, 240, foam);
    b = mix(mix(166, 100, depth) + wave * 32, 240, foam);
  } else {
    const t = rough(yaw * 6, up * 7);
    const crack = smooth(0.44, 0.5, t) * smooth(0.56, 0.5, t);
    const grain = noise(yaw * 60, up * 60) * 20;
    r = (92 + t * 96 + grain + warm * 14) * (1 - crack * 0.5);
    g = (86 + t * 88 + grain) * (1 - crack * 0.5);
    b = (76 + t * 78 + grain) * (1 - crack * 0.5);
  }
  out[at] = r;
  out[at + 1] = g;
  out[at + 2] = b;
  out[at + 3] = 255;
}

type People = { photo: (x: number, y: number) => number; count: number };

/** Paints every pixel from the direction it looks in. Without a direction it
 * stays empty. */
function paint(
  width: number,
  height: number,
  kind: number,
  direction: (x: number, y: number) => Vec3 | null,
  people: People | null = null,
): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d");
  if (!context) return canvas;
  const image = context.createImageData(width, height);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const dir = direction(x + 0.5, y + 0.5);
      if (!dir) continue;
      const at = (y * width + x) * 4;
      landscape(dir, kind, image.data, at);
      const photo = people?.photo(x + 0.5, y + 0.5) ?? -1;
      if (!people || photo < 0 || photo >= people.count) continue;
      const r = poseOf(photo, people.count).rotation;
      const person = walker(dir, [r[0][2], r[1][2], r[2][2]], photo);
      if (person) image.data.set(person, at);
    }
  }
  context.putImageData(image, 0, 0);
  return canvas;
}

const pngOf = (canvas: HTMLCanvasElement) => canvas.toDataURL("image/png").split(",")[1] ?? "";

function paintPhoto(index: number, count: number, people: boolean): string {
  const r = poseOf(index, count).rotation;
  const focal = (FOCAL * PREVIEW.width) / PHOTO.width;
  return pngOf(
    paint(
      PREVIEW.width,
      PREVIEW.height,
      0,
      (px, py) => {
        const x = (px - PREVIEW.width / 2) / focal;
        const y = -(py - PREVIEW.height / 2) / focal;
        return [
          r[0][0] * x + r[0][1] * y + r[0][2],
          r[1][0] * x + r[1][1] * y + r[1][2],
          r[2][0] * x + r[2][1] * y + r[2][2],
        ];
      },
      people ? { photo: () => index, count } : null,
    ),
  );
}

function sceneOf(project: ProjectStateResponse["project"]): Scene {
  const scene = new Scene();
  applyProjectToScene(scene, project, null, null);
  for (const image of scene.images) {
    image.imgW = PHOTO.width;
    image.imgH = PHOTO.height;
  }
  return scene;
}

/** The direction that a pixel of the base canvas shows. */
function directionOf(project: ProjectStateResponse["project"]): (x: number, y: number) => Vec3 {
  const { editor } = project;
  const g = rotationMatrixFromYawPitchRollDeg(
    editor.global_yaw_deg,
    editor.global_pitch_deg,
    editor.global_roll_deg,
  );
  const { settings } = sceneOf(project).view;
  return (x, y) => {
    const ray = worldDirForBaseOutput(
      normalizeProjectionId(editor.projection) as ProjectionId,
      settings as ProjectionSettings,
      editor.output_width,
      editor.output_height,
      x,
      y,
      editor.rectilinear_hfov_deg ?? 90,
      0,
      0,
    );
    return [
      g[0][0] * ray[0] + g[1][0] * ray[1] + g[2][0] * ray[2],
      g[0][1] * ray[0] + g[1][1] * ray[1] + g[2][1] * ray[2],
      g[0][2] * ray[0] + g[1][2] * ray[1] + g[2][2] * ray[2],
    ];
  };
}

/** What the engine would render: the crop of the panorama. */
function paintResult(
  project: ProjectStateResponse["project"],
  count: number,
  photoAt: ((project: ProjectStateResponse["project"]) => (x: number, y: number) => number) | null,
) {
  const { editor } = project;
  const crop = editor.crop_rect ?? {
    x: 0,
    y: 0,
    width: editor.output_width,
    height: editor.output_height,
  };
  const scale = 1100 / Math.max(crop.width, crop.height);
  const width = Math.max(1, Math.round(crop.width * scale));
  const height = Math.max(1, Math.round(crop.height * scale));
  const direction = directionOf(project);
  const photo = photoAt?.(project);
  const canvas = paint(
    width,
    height,
    0,
    (px, py) => direction(crop.x + px / scale - 0.5, crop.y + py / scale - 0.5),
    photo ? { photo: (px, py) => photo(crop.x + px / scale, crop.y + py / scale), count } : null,
  );
  return { png_base64: pngOf(canvas), width, height, warnings: [] };
}

function paintRecent(kind: number): string {
  return paint(320, 128, kind, (x, y) => {
    const yaw = ((x - 160) / 160) * 0.95;
    return [Math.tan(yaw), 0.12 - (y - 64) / 190, 1];
  }).toDataURL("image/jpeg", 0.85);
}
