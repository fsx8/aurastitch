// Command handlers of the browser mock that change its state.

import type { ProjectStateResponse } from "../app/types";
import type { EditorFramePart, ProjectOptimizeV1 } from "../app/types/editor";
import type { ControlPointV1 } from "../app/types/project";
import {
  rotationMatrixFromYawPitchRollDeg,
  yawPitchRollDegFromRotationMatrix,
} from "../workbench/math/euler";
import {
  PROFILE_BATCH_PATH,
  PROFILE_JOB_RESULT,
  PROFILE_PREVIEW_PNG_BASE64,
  PROFILE_PROJECT_PATH,
  clone,
} from "./fixtures";
import {
  createLoadImagePreviewResponse,
  createMaskOverlayResponse,
  createMaskOverlayResponseFor,
  createMockMaskPngBase64,
  createMockThumbPngBase64,
  mockMaskStateFor,
} from "./mockImages";
import { createSyntheticJob, mockCpErrorPx, mockCpList } from "./mockResponses";
import type { BatchListDetail, BatchListJob, MockMaskDab, MutableProfileData } from "./types";

/** An automatic crop: a margin around the canvas, larger for clean edges. */
function mockCrop(state: ProjectStateResponse, args: Record<string, unknown>) {
  const { output_width: baseW, output_height: baseH } = state.project.editor;
  const margin = args.fit === "clean" ? 0.1 : 0.05;
  let width = baseW * (1 - 2 * margin);
  let height = baseH * (1 - 2 * margin);
  const aspect = args.aspect as [number, number] | null | undefined;
  if (aspect) {
    const [a, b] = aspect;
    [width, height] = [Math.min(width, (height * a) / b), Math.min(height, (width * b) / a)];
  }
  return {
    x: Math.round((baseW - width) / 2),
    y: Math.round((baseH - height) / 2),
    width: Math.round(width),
    height: Math.round(height),
  };
}

function reorderImagesByIds(images: ProjectStateResponse["project"]["images"], newOrder: number[]) {
  const byId = new Map(images.map((image) => [image.id, image]));
  return newOrder
    .map((id) => byId.get(id))
    .filter((image): image is (typeof images)[number] => !!image);
}

/**
 * Seam-constraint mocks (ADR-0032). The overlay answers with the
 * authored-canvas dims sidecar (constraints_present so consumers can skip
 * drawing an empty raster); the mutations flip the mocked project's
 * `seam_constraints` marker so the tool surfaces react like the desktop
 * backend's (dirty flag included).
 */
export function handleSeamConstraintMutation(
  cmd: string,
  args: Record<string, unknown>,
  data: MutableProfileData,
) {
  switch (cmd) {
    case "seam_constraint_get_overlay": {
      const constraints = data.state.project.seam_constraints;
      return {
        png_base64: PROFILE_PREVIEW_PNG_BASE64,
        width: constraints?.canvas_width ?? data.state.project.editor.output_width,
        height: constraints?.canvas_height ?? data.state.project.editor.output_height,
        constraints_present: !!constraints,
      };
    }
    case "seam_constraint_apply_stroke": {
      const canvasWidth = Number(args.canvas_width ?? data.state.project.editor.output_width);
      const canvasHeight = Number(args.canvas_height ?? data.state.project.editor.output_height);
      const dabCount = Array.isArray(args.dabs) ? args.dabs.length : 0;
      data.state = markDirty({
        ...data.state,
        project: {
          ...data.state.project,
          seam_constraints: {
            canvas_width: canvasWidth,
            canvas_height: canvasHeight,
            layer: {
              path: "assets/seam_constraints_browser-mock.png",
              content_hash: `mock-${dabCount}-${String(args.image_id ?? "?")}`,
              width: canvasWidth,
              height: canvasHeight,
            },
          },
        },
      });
      return clone(data.state);
    }
    case "seam_spot_candidates": {
      const ids = data.state.project.images.filter((image) => image.enabled).map(({ id }) => id);
      const imageIds = ids.slice(0, 3);
      return {
        current: imageIds[0] ?? null,
        image_ids: imageIds,
        pngs_base64: imageIds.map((id) => createMockThumbPngBase64(id, true)),
      };
    }
    case "seam_constraint_clear":
      data.state = markDirty({
        ...data.state,
        project: { ...data.state.project, seam_constraints: null },
      });
      return clone(data.state);
    default:
      return undefined;
  }
}

export function markDirty(state: ProjectStateResponse) {
  return {
    ...state,
    dirty: true,
    undo: {
      ...state.undo,
      can_undo: true,
      undo_len: (state.undo?.undo_len ?? 0) + 1,
    },
  };
}

export function updateProjectState(
  data: MutableProfileData,
  updater: (state: ProjectStateResponse) => ProjectStateResponse,
) {
  data.state = updater(data.state);
  return clone(data.state);
}

export function handleProjectMutation(
  cmd: string,
  args: Record<string, unknown>,
  data: MutableProfileData,
) {
  switch (cmd) {
    case "project_set_metadata_placement_level_from_lines":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            metadata_placement: {
              ...(state.project.metadata_placement ?? {
                enabled: true,
                already_positioned_mode: "auto",
                detected_already_positioned: false,
                images: {},
              }),
              level_from_lines: Boolean(args.enabled),
            },
          },
        }),
      );
    case "project_set_image_enabled":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: state.project.images.map((image) =>
              image.id === Number(args.image_id)
                ? { ...image, enabled: Boolean(args.enabled), unplaced: null }
                : image,
            ),
          },
        }),
      );
    case "project_set_images_enabled": {
      const ids = new Set(((args.image_ids as number[]) ?? []).map(Number));
      const enabled = Boolean(args.enabled);
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: state.project.images.map((image) =>
              ids.has(image.id) ? { ...image, enabled, unplaced: null } : image,
            ),
          },
        }),
      );
    }
    case "metadata_set_output":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            metadata: {
              ...state.project.metadata,
              use_source_gps:
                args.use_source_gps === undefined
                  ? (state.project.metadata?.use_source_gps ?? null)
                  : (args.use_source_gps as boolean | null),
              use_source_orientation:
                args.use_source_orientation === undefined
                  ? (state.project.metadata?.use_source_orientation ?? null)
                  : (args.use_source_orientation as boolean | null),
              resolution_ppi:
                args.resolution_ppi === undefined
                  ? (state.project.metadata?.resolution_ppi ?? null)
                  : (args.resolution_ppi as number | null),
            },
          },
        }),
      );
    case "project_set_image_viewpoint_correction":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: state.project.images.map((image) =>
              image.id === Number(args.image_id)
                ? { ...image, viewpoint_correction: Boolean(args.enabled) }
                : image,
            ),
          },
        }),
      );
    case "project_set_image_pose": {
      const poseImageId = Number(args.image_id);
      return updateProjectState(data, (state) => {
        const solution = state.project.camera_solution;
        const pose = solution?.poses[String(poseImageId)];
        if (!solution || !pose) {
          throw new Error("No camera solution: run Align before editing image poses");
        }
        const [curYaw, curPitch, curRoll] = yawPitchRollDegFromRotationMatrix(pose.rotation);
        const yaw = args.yaw_deg == null ? curYaw : Number(args.yaw_deg);
        const pitch = args.pitch_deg == null ? curPitch : Number(args.pitch_deg);
        const roll = args.roll_deg == null ? curRoll : Number(args.roll_deg);
        return markDirty({
          ...state,
          project: {
            ...state.project,
            camera_solution: {
              ...solution,
              poses: {
                ...solution.poses,
                [String(poseImageId)]: {
                  ...pose,
                  rotation: rotationMatrixFromYawPitchRollDeg(yaw, pitch, roll),
                },
              },
            },
          },
        });
      });
    }
    case "project_set_image_photometric": {
      const photoIds = (args.image_ids as number[]) ?? [];
      const curveMode = args.response_curve_mode as string | null | undefined;
      return updateProjectState(data, (state) => {
        let curves = state.project.image_response_curves ?? {};
        if (curveMode != null) {
          curves = { ...curves };
          for (const id of photoIds) {
            if (curveMode === "auto") {
              delete curves[String(id)];
            } else if (curveMode === "linear") {
              curves[String(id)] = "linear";
            } else if (curveMode === "explicit") {
              curves[String(id)] = {
                explicit: { asset_id: String(args.response_curve_asset_id ?? "") },
              };
            }
          }
        }
        return markDirty({
          ...state,
          project: {
            ...state.project,
            images: state.project.images.map((image) => {
              if (!photoIds.includes(image.id)) return image;
              const next = { ...image };
              if (args.exposure_value != null) next.exposure_value = Number(args.exposure_value);
              if (args.exposure_automatic) next.exposure_gain_rgb = null;
              if (args.exposure_offset_stops != null) {
                const gain = 2 ** Number(args.exposure_offset_stops);
                next.exposure_gain_rgb = [gain, gain, gain];
              }
              if (args.kelvin_offset != null) {
                next.wb_kelvin_offset = Math.trunc(Number(args.kelvin_offset));
              }
              if (args.tint_offset != null) next.wb_tint_offset = Number(args.tint_offset);
              if (args.blend_priority != null) {
                // Blend Priority (neutral 100), same clamp as
                // the backend command.
                const p = Number(args.blend_priority);
                next.blend_priority = Number.isFinite(p)
                  ? Math.min(10000, Math.max(0, Math.round(p)))
                  : 100;
              }
              return next;
            }),
            image_response_curves: curves,
          },
        });
      });
    }
    case "project_remove_images": {
      const removed = new Set((args.image_ids as number[]) ?? []);
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: state.project.images.filter((image) => !removed.has(image.id)),
          },
        }),
      );
    }
    case "project_reorder_images":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: reorderImagesByIds(state.project.images, (args.new_order as number[]) ?? []),
          },
        }),
      );
    case "project_add_images": {
      const existingMax = Math.max(...data.state.project.images.map((image) => image.id), 0);
      const paths = ((args.paths as string[]) ?? []).filter(Boolean);
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: [
              ...state.project.images,
              ...paths.map((path, index) => ({
                id: existingMax + index + 1,
                image: { path },
                enabled: true,
                lens_group_id: null,
                exposure_group_id: null,
                wb_group_id: null,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0,
                viewpoint_correction: false,
              })),
            ],
          },
        }),
      );
    }
    case "project_set_photometric":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            photometric:
              (args.photometric as ProjectStateResponse["project"]["photometric"] | undefined) ??
              (args.settings as ProjectStateResponse["project"]["photometric"] | undefined) ??
              state.project.photometric,
            optimize:
              (args.optimize as ProjectOptimizeV1 | null | undefined) ?? state.project.optimize,
          },
        }),
      );
    // The Create panel's Advanced output-color-space dropdown.
    // Backend semantics (`project_set_output_color_profiles`): a null
    // argument CLEARS the profile (falls back to the legacy default) — the
    // browser-mock mirrors that exactly.
    case "project_set_output_color_profiles":
      return updateProjectState(data, (state) => {
        const output = state.project.output ?? {
          format: "png",
          colorspace: "srgb",
          input_assume: "srgb",
        };
        return markDirty({
          ...state,
          project: {
            ...state.project,
            output: {
              ...output,
              ldr_profile:
                args.ldr_profile == null ? null : String(args.ldr_profile).trim() || null,
              hdr_profile:
                args.hdr_profile == null ? null : String(args.hdr_profile).trim() || null,
            },
          },
        });
      });
    // "Send Temporary Copy to Batch Stitcher" snapshot path.
    case "project_save_temporary_copy":
      return `/profile/config/temporary-copies/large-project-send-${Date.now()}.project.json`;
    case "project_auto_detect_brackets":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            photometric: {
              ...state.project.photometric,
              hdr_workflow: "merge_to_hdr",
            },
          },
        }),
      );
    case "project_set_control_point_assistant":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            control_point_assistant: {
              ...state.project.control_point_assistant,
              ...Object.fromEntries(
                Object.entries(args).filter(([, value]) => value !== null && value !== undefined),
              ),
            },
          },
        }),
      );
    // ---- control-point editing ----
    case "cp_list":
      return mockCpList(
        data,
        args.image_i == null ? undefined : Number(args.image_i),
        args.image_j == null ? undefined : Number(args.image_j),
      );
    case "cp_add": {
      const imageI = Number(args.image_i);
      const imageJ = Number(args.image_j);
      const pointI = args.point_i as [number, number];
      const pointJ = args.point_j as [number, number];
      return updateProjectState(data, (state) => {
        const cps = state.project.control_points;
        if (cps && cps.version !== 1) {
          throw new Error("cp_add supports the pair (V1) control-point representation");
        }
        const existing: ControlPointV1[] = cps && cps.version === 1 ? [...cps.points] : [];
        existing.push({
          id: `browser-mock-cp-${existing.length + 1}`,
          image_i: imageI,
          image_j: imageJ,
          point_i: pointI,
          point_j: pointJ,
          enabled: true,
          // Backend stores None and resolves the manual default (3.0) at
          // solve time; storing 1 here under-weighted manual CPs in mocks.
          weight: null,
        });
        return markDirty({
          ...state,
          solution_stale: true,
          project: { ...state.project, control_points: { version: 1, points: existing } },
        });
      });
    }
    case "cp_delete":
    case "cp_delete_worst": {
      let deleteIndex = Number(args.cp_index ?? NaN);
      if (cmd === "cp_delete_worst") {
        const listed = mockCpList(data).points.filter((point) => point.error_px != null);
        if (listed.length === 0) {
          throw new Error("no control-point residuals available: align the project first");
        }
        deleteIndex = listed.reduce((worst, point) =>
          (point.error_px ?? 0) > (worst.error_px ?? 0) ? point : worst,
        ).index;
      }
      return updateProjectState(data, (state) => {
        const cps = state.project.control_points;
        const points = cps && cps.version === 1 ? cps.points : [];
        if (deleteIndex < 0 || deleteIndex >= points.length) {
          throw new Error("control point index out of range");
        }
        const remaining = points.filter((_, index) => index !== deleteIndex);
        return markDirty({
          ...state,
          solution_stale: true,
          project: {
            ...state.project,
            control_points: remaining.length > 0 ? { version: 1, points: remaining } : null,
          },
        });
      });
    }
    case "cp_delete_many": {
      const doomed = new Set(args.indices as number[]);
      const cps = data.state.project.control_points;
      const points = cps && cps.version === 1 ? cps.points : [];
      if ([...doomed].some((index) => index < 0 || index >= points.length)) {
        throw new Error("control point index out of range");
      }
      const kept = points.filter((_, index) => !doomed.has(index));
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          solution_stale: true,
          project: {
            ...state.project,
            control_points: kept.length > 0 ? { version: 1, points: kept } : null,
          },
        }),
      );
    }
    case "cp_delete_all":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          solution_stale: true,
          project: { ...state.project, control_points: null },
        }),
      );
    case "cp_cleanup_non_adjacent": {
      // Mirrors the backend's CLI-cleanup filter: index distance, plus graph
      // distance over the adjacency of the mock CPs' own pair graph.
      const maxIndex = args.max_index_distance == null ? null : Number(args.max_index_distance);
      const maxGraph = args.max_graph_distance == null ? null : Number(args.max_graph_distance);
      if (maxIndex == null && maxGraph == null) {
        throw new Error("provide at least one of max_index_distance / max_graph_distance");
      }
      const cps = data.state.project.control_points;
      const points = cps && cps.version === 1 ? cps.points : [];
      // Adjacency over the mock CP pairs (co-pointed images are neighbors).
      const adjacency = new Map<number, Set<number>>();
      const link = (i: number, j: number) => {
        if (!adjacency.has(i)) adjacency.set(i, new Set());
        if (!adjacency.has(j)) adjacency.set(j, new Set());
        adjacency.get(i)!.add(j);
        adjacency.get(j)!.add(i);
      };
      for (const point of points) link(point.image_i, point.image_j);
      const graphDist = (from: number, to: number): number => {
        if (from === to) return 0;
        const visited = new Set<number>([from]);
        let frontier = [from];
        let dist = 0;
        while (frontier.length > 0) {
          dist += 1;
          const next: number[] = [];
          for (const node of frontier) {
            for (const neighbor of adjacency.get(node) ?? []) {
              if (neighbor === to) return dist;
              if (!visited.has(neighbor)) {
                visited.add(neighbor);
                next.push(neighbor);
              }
            }
          }
          frontier = next;
        }
        return Number.MAX_SAFE_INTEGER;
      };
      const kept = points.filter((point) => {
        if (maxIndex != null && Math.abs(point.image_i - point.image_j) > maxIndex) return false;
        if (maxGraph != null && graphDist(point.image_i, point.image_j) > maxGraph) return false;
        return true;
      });
      const removed = points.length - kept.length;
      return {
        removed,
        before: points.length,
        after: kept.length,
        auto_before: points.length,
        auto_after: kept.length,
        state: updateProjectState(data, (state) =>
          markDirty({
            ...state,
            solution_stale: true,
            project: {
              ...state.project,
              control_points: kept.length > 0 ? { version: 1, points: kept } : null,
            },
          }),
        ),
      };
    }
    case "optimizer_run": {
      // Thin-wrapper semantics: the solve persists a fresh solution, so the
      // staleness flag clears and the reported mean error tracks the mock CPs.
      updateProjectState(data, (state) => {
        const cps = state.project.control_points;
        const errors =
          cps && cps.version === 1
            ? cps.points.map((point) =>
                mockCpErrorPx(point as { point_i: [number, number]; point_j: [number, number] }),
              )
            : [];
        const mean = errors.length > 0 ? errors.reduce((a, b) => a + b, 0) / errors.length : 0.4;
        const solution = state.project.camera_solution;
        return markDirty({
          ...state,
          solution_stale: false,
          project: {
            ...state.project,
            camera_solution: solution
              ? { ...solution, mean_reprojection_error_px: Math.round(mean * 100) / 100 }
              : solution,
          },
        });
      });
      const synthetic = createSyntheticJob("optimize", data.jobs);
      data.jobs = [synthetic, ...data.jobs];
      data.jobDetails[synthetic.id] = {
        job: synthetic,
        logs: [
          {
            ts: synthetic.started_at,
            level: "info",
            message: "Optimizer run queued (browser-mock)",
          },
        ],
        result_json: JSON.stringify(PROFILE_JOB_RESULT),
      };
      return synthetic.id;
    }
    case "job_start_closer_search": {
      // The mock finds enough points for every photo but a blurred one.
      const imageId = Number(args.image_id);
      const photo = data.state.project.images.find((image) => image.id === imageId);
      if (!photo) throw new Error(`image_id out of range: ${imageId}`);
      const connected = photo.unplaced !== "blurred";
      if (connected) {
        updateProjectState(data, (state) =>
          markDirty({
            ...state,
            project: {
              ...state.project,
              images: state.project.images.map((image) =>
                image.id === imageId ? { ...image, enabled: true, unplaced: null } : image,
              ),
            },
          }),
        );
      }
      const synthetic = createSyntheticJob("closer_search", data.jobs);
      data.jobs = [synthetic, ...data.jobs];
      data.jobDetails[synthetic.id] = {
        job: synthetic,
        logs: [],
        result_json: JSON.stringify({
          connected,
          points: connected ? 42 : 0,
          best_pair: connected ? Math.max(0, imageId - 1) : null,
          mean_reprojection_error_px: connected ? 1.2 : null,
        }),
      };
      return synthetic.id;
    }
    case "settings_set_restore_last_session":
      return updateProjectState(data, (state) => ({
        ...state,
        session_restore_enabled: Boolean(args.enabled),
      }));
    case "settings_set_preferences":
      data.state = {
        ...data.state,
        preferences: clone(args.preferences as ProjectStateResponse["preferences"]),
      };
      return {
        preferences: clone(data.state.preferences),
        preferences_sources: clone(data.state.preferences_sources ?? {}),
        managed_defaults_path: data.state.managed_defaults_path ?? null,
        managed_defaults_warnings: clone(data.state.managed_defaults_warnings ?? []),
      };
    case "project_undo":
    case "project_redo": {
      // Honest undo/redo semantics matching the backend: undo pops the stack
      // (undo_len decrements) instead of the old markDirty default that
      // INCREMENTED undo_len and set dirty=true, hiding undo regressions.
      const isUndo = cmd === "project_undo";
      const undoLen = data.state.undo.undo_len;
      const redoLen = data.state.undo.redo_len;
      if (isUndo && undoLen <= 1) {
        throw new Error("nothing to undo");
      }
      if (!isUndo && redoLen <= 0) {
        throw new Error("nothing to redo");
      }
      data.state = {
        ...data.state,
        dirty: isUndo ? data.state.dirty : true,
        undo: {
          ...data.state.undo,
          undo_len: isUndo ? undoLen - 1 : undoLen + 1,
          redo_len: isUndo ? redoLen + 1 : redoLen - 1,
        },
      };
      return clone(data.state);
    }
    default:
      if (cmd.startsWith("project_")) {
        data.state = markDirty(data.state);
        return clone(data.state);
      }
      return undefined;
  }
}

export function handleEditorMutation(
  cmd: string,
  args: Record<string, unknown>,
  data: MutableProfileData,
) {
  switch (cmd) {
    case "editor_set_output_size": {
      const width = Math.round(Number(args.width ?? 0));
      const height = Math.round(Number(args.height ?? 0));
      if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) {
        throw new Error("width/height must be non-zero");
      }
      return updateProjectState(data, (state) => {
        const editor = state.project.editor;
        const old = editor.crop_rect;
        const baseW = Math.max(1, editor.output_width);
        const baseH = Math.max(1, editor.output_height);
        const cropped = args.cropped === true && !!old && old.width > 0 && old.height > 0;
        const newW = Math.min(
          16384,
          Math.max(1, Math.round(cropped ? (width * baseW) / old!.width : width)),
        );
        const newH = Math.min(
          16384,
          Math.max(1, Math.round(cropped ? (height * baseH) / old!.height : height)),
        );
        const crop = old
          ? (() => {
              const x = Math.round((old.x * newW) / baseW);
              const y = Math.round((old.y * newH) / baseH);
              const w = cropped
                ? width * baseW > 16384 * old.width
                  ? Math.max(1, Math.round((old.width * newW) / baseW))
                  : Math.min(width, newW)
                : Math.round(((old.x + old.width) * newW) / baseW) - x;
              const h = cropped
                ? height * baseH > 16384 * old.height
                  ? Math.max(1, Math.round((old.height * newH) / baseH))
                  : Math.min(height, newH)
                : Math.round(((old.y + old.height) * newH) / baseH) - y;
              return w > 0 && h > 0
                ? { x: Math.min(x, newW - w), y: Math.min(y, newH - h), width: w, height: h }
                : null;
            })()
          : null;
        return markDirty({
          ...state,
          project: {
            ...state.project,
            editor: {
              ...editor,
              output_width: newW,
              output_height: newH,
              crop_rect: crop,
            },
          },
        });
      });
    }
    case "editor_set_detail_viewer":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            editor_ui: {
              ...state.project.editor_ui,
              detail_viewer: {
                ...state.project.editor_ui.detail_viewer,
                mode:
                  (args.mode as "zoom" | "perspective" | null) ??
                  state.project.editor_ui.detail_viewer.mode,
                zoom:
                  args.zoom == null
                    ? state.project.editor_ui.detail_viewer.zoom
                    : Number(args.zoom),
                source_image_id:
                  args.source_image_id === undefined
                    ? state.project.editor_ui.detail_viewer.source_image_id
                    : (args.source_image_id as number | null),
              },
            },
          },
        }),
      );
    case "editor_set_post_process_preview_mode":
      return updateProjectState(data, (state) => ({
        ...state,
        editor_preview_mode:
          (args.preview_mode as ProjectStateResponse["editor_preview_mode"] | undefined) ??
          state.editor_preview_mode,
        project: {
          ...state.project,
          editor_ui: {
            ...state.project.editor_ui,
            post_process: {
              ...(state.project.editor_ui.post_process ?? {}),
              preview_mode:
                (args.preview_mode as "display_referred" | "true_hdr" | undefined) ??
                state.project.editor_ui.post_process?.preview_mode,
            },
          },
        },
      }));
    case "editor_set_overlays":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            editor_ui: {
              ...state.project.editor_ui,
              overlays: {
                ...state.project.editor_ui.overlays,
                ...args,
              },
            },
          },
        }),
      );
    case "editor_auto_crop":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            editor: { ...state.project.editor, crop_rect: mockCrop(state, args) },
          },
        }),
      );
    case "editor_reframe":
      return updateProjectState(data, (state) => {
        const parts = args.parts as EditorFramePart[];
        const editor = { ...state.project.editor };
        if (parts.includes("horizon")) {
          editor.global_pitch_deg = 0;
          editor.global_roll_deg = 0;
        }
        if (parts.includes("projection")) editor.global_yaw_deg = 0;
        if (parts.includes("crop")) editor.crop_rect = mockCrop(state, {});
        return markDirty({ ...state, project: { ...state.project, editor } });
      });
    case "editor_reset_crop":
      // Mirror the backend: clears editor.crop_rect and returns the full
      // project state (a missing handler made the panel apply `null` and
      // blank the whole harness session).
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: { ...state.project, editor: { ...state.project.editor, crop_rect: null } },
        }),
      );
    case "editor_set_crop_rect":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            editor: {
              ...state.project.editor,
              crop_rect: clone(args as ProjectStateResponse["project"]["editor"]["crop_rect"]),
            },
          },
        }),
      );
    case "editor_set_rotation":
      // The backend command takes `yaw_deg`/`pitch_deg`/`roll_deg`; the
      // historical `global_*_deg` names matched no caller, so the mock
      // silently ignored every rotation change.
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            editor: {
              ...state.project.editor,
              global_yaw_deg:
                args.yaw_deg == null ? state.project.editor.global_yaw_deg : Number(args.yaw_deg),
              global_pitch_deg:
                args.pitch_deg == null
                  ? state.project.editor.global_pitch_deg
                  : Number(args.pitch_deg),
              global_roll_deg:
                args.roll_deg == null
                  ? state.project.editor.global_roll_deg
                  : Number(args.roll_deg),
            },
          },
        }),
      );
    case "editor_set_view_offset":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            editor: {
              ...state.project.editor,
              view_offset_u:
                args.view_offset_u == null
                  ? state.project.editor.view_offset_u
                  : Number(args.view_offset_u),
              view_offset_v:
                args.view_offset_v == null
                  ? state.project.editor.view_offset_v
                  : Number(args.view_offset_v),
            },
          },
        }),
      );
    default:
      if (cmd.startsWith("editor_")) {
        return updateProjectState(data, (state) => markDirty(state));
      }
      return undefined;
  }
}

export function handleMaskMutation(
  cmd: string,
  args: Record<string, unknown>,
  data: MutableProfileData,
) {
  switch (cmd) {
    case "load_image_preview":
      return createLoadImagePreviewResponse(String(args.path ?? ""));
    case "load_image_preview_by_id": {
      const id = Number(args.image_id ?? 0);
      return {
        png_base64: createMockThumbPngBase64(id, false),
        original_width: 8192,
        original_height: 5464,
        preview_width: 96,
        preview_height: 64,
      };
    }
    case "image_render_warped_thumb": {
      // The real backend falls back to a lens-assumption pose pre-align
      // (identity + lens-group params), so the mock mirrors that: a warped
      // thumb when a solution exists, a lens-assumption thumb otherwise.
      const id = Number(args.image_id ?? 0);
      const warped = !!data.state.project.camera_solution;
      return {
        png_base64: createMockThumbPngBase64(id, warped),
        original_width: 96,
        original_height: 76,
        preview_width: 96,
        preview_height: 76,
      };
    }
    case "mask_get_overlay":
      return createMaskOverlayResponseFor(data, args);
    case "mask_suggest_deghost_exclude_get_overlay":
    case "mask_suggest_semantic_get_overlay":
      return {
        ...createMaskOverlayResponse(),
        mask_present: true,
      };
    case "mask_suggest_semantic_plugin_ids":
      return ["semantic:empty-v1"];
    case "mask_draw_brush_stroke": {
      // Record the stroke's dabs so a following `mask_save_png` synthesizes a
      // raster that actually contains the painted pixels (like the backend).
      const mask = mockMaskStateFor(data, Number(args.image_id ?? 0));
      const dabs = Array.isArray(args.dabs) ? (args.dabs as MockMaskDab[]) : [];
      for (const dab of dabs) {
        mask.dabs.push({
          x: Number(dab.x ?? 0),
          y: Number(dab.y ?? 0),
          radius: Number(args.radius ?? 0),
          channel: Number(args.channel ?? 0),
          value: Number(args.value ?? 255),
          hardness: Number(args.hardness ?? 1),
        });
      }
      break;
    }
    case "mask_fill": {
      const mask = mockMaskStateFor(data, Number(args.image_id ?? 0));
      mask.fills.push({
        channel: Number(args.channel ?? 0),
        value: Number(args.value ?? 255),
      });
      break;
    }
    case "mask_clear": {
      const mask = mockMaskStateFor(data, Number(args.image_id ?? 0));
      mask.dabs = [];
      mask.fills = [];
      mask.loadedPngBase64 = null;
      break;
    }
    case "mask_load_png": {
      const imageId = Number(args.image_id ?? 0);
      const path = String(args.path ?? "");
      // The picked path's content comes from the fake file store (e2e scripts
      // it via window.__AURASTITCH_MOCK_DIALOGS__.setFile); a store miss falls
      // back to a deterministic stand-in so the flow stays exercisable.
      const content =
        data.dialogs.files.get(path) ?? createLoadImagePreviewResponse(path).png_base64;
      mockMaskStateFor(data, imageId).loadedPngBase64 = content;
      data.dialogs.loadedMasks.push({ image_id: imageId, path });
      break;
    }
    case "mask_save_png": {
      const imageId = Number(args.image_id ?? 0);
      const outPath = String(args.out_path ?? "");
      // Mirror the backend writing the sidecar: the synthesized raster lands
      // in the fake file store (so a later Load of the same path round-trips)
      // and in the e2e capture for pixel-level assertions.
      const pngBase64 = createMockMaskPngBase64(data, imageId);
      data.dialogs.files.set(outPath, pngBase64);
      data.dialogs.savedMasks.push({ image_id: imageId, out_path: outPath, png_base64: pngBase64 });
      return { path: outPath, width: 0, height: 0 };
    }
    default:
      if (cmd.startsWith("mask_")) {
        return updateProjectState(data, (state) => markDirty(state));
      }
      return undefined;
  }
  return updateProjectState(data, (state) => markDirty(state));
}

export function handleBatchMutation(
  cmd: string,
  args: Record<string, unknown>,
  data: MutableProfileData,
) {
  // Queue ops address lists via state_path; batch_list_get uses path.
  const statePath = String(args.state_path ?? args.path ?? PROFILE_BATCH_PATH);
  const detail = data.batchLists[statePath];
  const queueStatus = data.queueStatusByPath[statePath];

  switch (cmd) {
    case "batch_list_get":
      return clone(detail);
    case "batch_list_create": {
      const path = String(args.path ?? `/profile/batch/profile-${Date.now()}.batch.json`);
      const created = clone(data.batchLists[PROFILE_BATCH_PATH]);
      created.path = path;
      data.batchLists[path] = created;
      data.queueStatusByPath[path] = {
        state_path: path,
        running: false,
        paused: false,
        cancel_requested: false,
        job_id: null,
      };
      return clone(created);
    }
    // "Save and send to Batch Stitcher": append the project as one
    // pending job (create the list when missing), mirroring the backend
    // command's de-duplication.
    case "batch_list_add_project_job": {
      const path = String(args.state_path ?? PROFILE_BATCH_PATH);
      const projectPath = String(args.project_path ?? PROFILE_PROJECT_PATH);
      const outputDir = String(args.output_dir ?? "/profile/batch/out");
      const job: BatchListJob = {
        id: `mock-job-${(data.batchLists[path]?.jobs.length ?? 0) + 1}-${projectPath.split("/").pop()}`,
        name: args.name == null ? "" : String(args.name),
        project_path: projectPath,
        output_dir: outputDir,
        status: "pending",
        attempts: 0,
        last_error: null,
        started_at: null,
        finished_at: null,
      };
      const existing = data.batchLists[path];
      if (existing && existing.jobs.some((candidate) => candidate.project_path === projectPath)) {
        throw new Error("this project is already queued in the batch list");
      }
      const detail: BatchListDetail = existing
        ? {
            ...clone(existing),
            jobs: [...existing.jobs, job],
          }
        : {
            path,
            total_jobs: 1,
            pending_jobs: 1,
            running_jobs: 0,
            done_jobs: 0,
            failed_jobs: 0,
            recovery_note: null,
            jobs: [job],
          };
      detail.total_jobs = detail.jobs.length;
      detail.pending_jobs = detail.jobs.filter(
        (candidate) => candidate.status === "pending",
      ).length;
      detail.running_jobs = detail.jobs.filter(
        (candidate) => candidate.status === "running",
      ).length;
      detail.done_jobs = detail.jobs.filter((candidate) => candidate.status === "done").length;
      detail.failed_jobs = detail.jobs.filter((candidate) => candidate.status === "failed").length;
      data.batchLists[path] = detail;
      if (!data.queueStatusByPath[path]) {
        data.queueStatusByPath[path] = {
          state_path: path,
          running: false,
          paused: false,
          cancel_requested: false,
          job_id: null,
        };
      }
      return clone(detail);
    }
    case "batch_list_combine": {
      const into = String(args.into ?? statePath);
      const next = clone(detail ?? data.batchLists[PROFILE_BATCH_PATH]);
      next.path = into;
      data.batchLists[into] = next;
      return {
        into,
        mode: String(args.mode ?? "append"),
        policy: args.policy == null ? null : String(args.policy),
        steps: ((args.from_paths as string[]) ?? []).map((from) => ({ from })),
        detail: clone(next),
      };
    }
    case "batch_lock_info":
      return {
        version: 1,
        lock_path: `${statePath}.lock`,
        owner: "browser-mock",
        modified_at: new Date().toISOString(),
        timeout_ms: 30000,
        stale_after_ms: 60000,
      };
    case "batch_queue_status":
      return clone(queueStatus);
    case "batch_job_read_log":
      return "[09:12:10] queued in profile harness\n[09:12:14] preparing assets\n[09:12:21] blending tiles";
    case "batch_job_read_report_json":
      return JSON.stringify({ summary: "Profile harness batch report" }, null, 2);
    case "batch_job_read_run_report_json":
      return JSON.stringify(
        {
          output_path: "/profile/batch/out-04/pano.jpg",
          output_dir: "/profile/batch/out-04",
          run_report: {
            gpu: { warp_sampling: { used: true, selected_device_name: "Apple M3 Max" } },
          },
        },
        null,
        2,
      );
    case "batch_queue_start":
      data.queueStatusByPath[statePath] = {
        ...queueStatus,
        running: true,
        paused: false,
      };
      return `queue-${Date.now()}`;
    case "batch_queue_pause":
      // Real backend: `running` is registry membership (true until the queue
      // job ends); pause only sets the flag. The surface's Stop-from-paused
      // path depends on running staying true.
      data.queueStatusByPath[statePath] = { ...queueStatus, running: true, paused: true };
      return null;
    case "batch_queue_resume":
      data.queueStatusByPath[statePath] = { ...queueStatus, running: true, paused: false };
      return null;
    case "batch_queue_cancel":
      data.queueStatusByPath[statePath] = {
        ...queueStatus,
        running: false,
        cancel_requested: true,
      };
      return null;
    case "batch_job_retry":
    case "batch_job_cancel":
      if (!detail) return null;
      data.batchLists[statePath] = {
        ...detail,
        jobs: detail.jobs.map((job) =>
          job.id === String(args.job_id)
            ? {
                ...job,
                status: cmd === "batch_job_retry" ? "pending" : "failed",
              }
            : job,
        ),
      };
      return clone(data.batchLists[statePath]);
    default:
      if (cmd.startsWith("batch_")) {
        console.warn(`[browser-mock] returning canned batch data for unimplemented command ${cmd}`);
        return detail ? clone(detail) : null;
      }
      return undefined;
  }
}
