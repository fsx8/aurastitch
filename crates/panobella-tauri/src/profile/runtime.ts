// Browser mock of the native APIs: installs it and dispatches each command.

import { mockConvertFileSrc, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { ProjectStateResponse } from "../app/types";
import type { StitchMode } from "../app/types/editor";
import type { UiModeTabId } from "../uiMode";
import {
  DEFAULT_GPU_DEVICES,
  DEFAULT_LAUNCH_CONTEXT,
  DEFAULT_MONITOR_STATUS,
  PROFILE_JOB_RESULT,
  PROFILE_PREVIEW_PNG_BASE64,
  PROFILE_PROJECT_PATH,
  clone,
  createProfileData,
  inferMockOsName,
  normalizeTab,
  readGlParityFixture,
} from "./fixtures";
import { createMockDetailPngBase64, createVignettingCurvePngBase64 } from "./mockImages";
import {
  advanceMockJobs,
  createBatchBuilderPlan,
  createControlPointAssistantReport,
  createHelpPage,
  createLensDbAutoMatchResponse,
  createMetadataFixPreview,
  createOpenPathPlan,
  createResponseCurveEstimate,
  createSyntheticJob,
} from "./mockResponses";
import {
  handleBatchMutation,
  handleEditorMutation,
  handleMaskMutation,
  handleProjectMutation,
  handleSeamConstraintMutation,
  markDirty,
  updateProjectState,
} from "./mutations";
import { createPictureScenario, type MockDispatch } from "./pictureScenario";
import type { ProfileScenario } from "./types";

export type { MockDialogFake } from "./types";

function installStorageSeed(tab: UiModeTabId, state: ProjectStateResponse) {
  localStorage.setItem("panobella.tab.untitled", tab);
  localStorage.setItem(`panobella.tab.${state.project_path ?? "untitled"}`, tab);
}

export function installBrowserMockRuntime(searchParams: URLSearchParams) {
  const scenario: ProfileScenario = "large-project";
  const selectedTab = normalizeTab(searchParams.get("tab"));
  const glParityFixture = readGlParityFixture(searchParams);
  // Seed: `&poor-fit=1` makes the mock's align
  // job result carry the backend's structured PlanarMosaic suggestion (a
  // poor rotation-only solve), so the shell banner e2e can drive the real
  // condition deterministically.
  const poorFitSeed = searchParams.get("poor-fit") === "1";
  const data = createProfileData();
  let dialogSaveCounter = 0;

  if (glParityFixture) {
    // Replace the synthetic project wholesale — images, camera
    // solution, editor state and photometrics come from the generator so the
    // PE renders exactly the fixture scene the engine frames were rendered
    // from. Everything else (preferences, jobs, dialogs) keeps the defaults.
    data.state = {
      ...data.state,
      project: glParityFixture.project as unknown as ProjectStateResponse["project"],
      project_path: `/profile/gl-parity/${glParityFixture.caseName}.panobella.json`,
      dirty: false,
      editor_preview_mode: "display_referred",
      solution_stale: false,
    };
  }

  // `&window=picture`: a small photo set for the new main window.
  const picture =
    searchParams.get("window") === "picture" ? createPictureScenario(searchParams, data) : null;
  const around = picture?.around ?? ((dispatch: MockDispatch) => dispatch);

  installStorageSeed(selectedTab, data.state);
  mockWindows("main");
  mockConvertFileSrc(inferMockOsName());
  mockIPC(
    around((cmd, rawArgs) => {
      const args = (rawArgs ?? {}) as Record<string, unknown>;

      if (glParityFixture) {
        // Fixture-scoped overrides ahead of the canned handlers: the texture
        // seam serves the real generator PNGs (the renderer's principal points
        // need the true 512×256 source size) and the read serves the
        // engine's solved gains through the production shape.
        if (cmd === "load_image_preview_by_id") {
          const id = Number(args.image_id ?? 0);
          const image = glParityFixture.images.find((candidate) => candidate.id === id);
          if (!image) throw new Error(`gl-parity fixture: no image ${id}`);
          return {
            png_base64: image.pngBase64,
            original_width: image.width,
            original_height: image.height,
            preview_width: image.width,
            preview_height: image.height,
          };
        }
        if (cmd === "editor_get_render_extras") {
          return { gains: glParityFixture.gains, seam: null };
        }
      }

      switch (cmd) {
        case "app_get_launch_context":
          return clone(DEFAULT_LAUNCH_CONTEXT);
        case "settings_get":
          return {
            preferences: clone(data.state.preferences),
            preferences_sources: clone(data.state.preferences_sources ?? {}),
            managed_defaults_path: data.state.managed_defaults_path ?? null,
            managed_defaults_warnings: clone(data.state.managed_defaults_warnings ?? []),
          };
        case "settings_list_gpu_devices":
          return clone(DEFAULT_GPU_DEVICES);
        case "settings_get_monitor_preview_status":
          return clone(DEFAULT_MONITOR_STATUS);
        case "image_dimensions": {
          const path = String(args.path ?? "");
          const match = path.match(/capture-(\d+)/);
          const index = Number(match?.[1] ?? "1");
          return {
            width: 8192,
            height: index % 3 === 0 ? 5464 : 4096,
          };
        }
        case "image_embedded_metadata_summary":
          return {
            format: "jpeg",
            image_width: 8192,
            image_height: 4096,
            photosphere_equirect: true,
            gps: null,
            heading_deg: 0,
            pitch_deg: 0,
            roll_deg: 0,
          };
        case "editor_render_preview":
          return {
            png_base64: PROFILE_PREVIEW_PNG_BASE64,
            width: 2048,
            height: 1024,
            warnings: [],
          };
        case "detail_view_render":
          // Synthetic detail sample (512² patch) for the Detail Viewer
          // window in the browser harness; the desktop command renders the
          // real 1:1 crop.
          return {
            png_base64: createMockDetailPngBase64(),
            width: 512,
            height: 512,
          };
        case "detail_view_save_snapshot": {
          // The harness has no pipeline render: hand back the same synthetic
          // patch dimensions and echo the (dialog-provided) path so the save
          // flow stays exercisable.
          const outPath = String(args.out_path ?? "/profile/out/detail-snapshot.png");
          dialogSaveCounter += 1;
          return { width: 512, height: 512, path: outPath };
        }
        case "sample_pixel_color": {
          // Deterministic synthetic sample (a mid-orange) so the Color sampler
          // readout is exercisable in the browser harness; the desktop command
          // renders the 9px linear window through the pipeline.
          const u = Number(args.u ?? 0.5);
          const v = Number(args.v ?? 0.5);
          const r8 = Math.round(u * 255);
          const g8 = 128;
          const b8 = Math.round((1 - v) * 255);
          return {
            rgb8: [r8, g8, b8],
            rgb_f32: [r8 / 255, g8 / 255, b8 / 255],
            u,
            v,
            x_base: Math.round(u * 4000),
            y_base: Math.round(v * 2000),
            preview_mode:
              data.state.editor_preview_mode === "true_hdr" ? "true_hdr" : "display_referred",
          };
        }
        case "editor_get_render_extras":
          // Read: no solved gains in the mock (the renderer falls back to
          // project overrides, else 1). A small synthetic SeamMap label map
          // (two halves) exercises the seams-mode GL boundary rendering in the
          // browser harness; the real desktop run publishes the pipeline's map.
          return {
            gains: null,
            seam: {
              width: 64,
              height: 32,
              labels: Array.from({ length: 64 * 32 }, (_, i) => (i % 64 < 32 ? 1 : 2)),
            },
          };
        case "lens_profiles_get_status":
          return {
            profiles: [],
            lens_groups: [],
          };
        case "project_get":
          return clone(data.state);
        case "project_defaults":
          return {
            ...clone(data.state.project),
            images: [],
            lens_groups: [],
            masks: {},
            control_points: null,
            camera_solution: null,
            seam_constraints: null,
          };
        case "project_save": {
          const path = args.path == null ? null : String(args.path);
          data.state = {
            ...data.state,
            dirty: false,
            undo: {
              ...data.state.undo,
              can_undo: data.state.undo?.can_undo ?? false,
              undo_len: data.state.undo?.undo_len ?? 0,
            },
            project_path: path ?? data.state.project_path,
          };
          return clone(data.state);
        }
        case "jobs_list":
          return clone(advanceMockJobs(data.jobs, data));
        case "job_get": {
          const detail = data.jobDetails[String(args.job_id)];
          if (!detail) return null;
          const [advanced] = advanceMockJobs([detail.job], data);
          return clone({ ...detail, job: advanced });
        }
        case "recipes_list_builtin":
          return clone(data.recipes);
        case "project_list_recovery_points":
          return [];
        case "cache_stats":
          return {
            cache_dir: "/profile/cache",
            total_bytes: 2147483648,
            bytes_by_namespace: {
              preview: 734003200,
              render: 939524096,
              masks: 474480640,
            },
          };
        case "app_register_session_target":
        case "app_unregister_session_target":
        case "app_open_path_in_new_window":
        case "app_get_recent_files":
        case "open_path":
        case "open_containing_folder":
        case "external_tools_open_path":
          return cmd === "app_get_recent_files"
            ? [
                { path: PROFILE_PROJECT_PATH, kind: "project" },
                { path: "/profile/viewer/pano-equirect.jpg", kind: "viewer" },
              ]
            : null;
        case "external_tools_get_config":
          return {
            config_path: "/profile/config/external_tools.json",
            data: {
              version: 1,
              editors: [
                {
                  id: "ps",
                  name: "Photoshop",
                  executable: "/Applications/Adobe Photoshop 2025.app",
                  args: ["{path}"],
                },
                {
                  id: "affinity",
                  name: "Affinity Photo",
                  executable: "/Applications/Affinity Photo 2.app",
                  args: ["{path}"],
                },
              ],
              presets: [
                {
                  id: "layers-review",
                  name: "Layers Review",
                  editor_id: "ps",
                  out_dir: "/profile/roundtrip/layers-review",
                  open: "manifest",
                  kind: {
                    type: "layers",
                    downscale: 2,
                    format: "tiff",
                    layers_mode: "rgba",
                    include_masks: true,
                    include_seam: true,
                    compression: "lzw",
                    bigtiff: "auto",
                    photoshop_bridge: true,
                  },
                },
              ],
            },
          };
        case "external_tools_save_config":
          return {
            config_path: "/profile/config/external_tools.json",
            data: clone(args.config),
          };
        case "roundtrip_reimport_handoff":
        case "roundtrip_reimport_layers":
          return {
            changed: ["patches", "masks"],
            preview_only: Boolean(args.dry_run),
            summary: "Profile harness reimport report",
          };
        case "roundtrip_layers_bridge_photoshop":
          return {
            out: args.out_path ?? "/profile/roundtrip/photoshop_import.jsx",
          };
        case "help_get_page":
          return createHelpPage(String(args.doc_path ?? "docs/browser-mock.md"));
        case "help_get_asset_base64":
          return {
            asset_path: String(args.asset_path ?? "docs/assets/browser-mock.png"),
            mime: "image/png",
            base64: PROFILE_PREVIEW_PNG_BASE64,
          };
        case "open_external":
          return null;
        case "app_plan_open_paths":
          return createOpenPathPlan(((args.paths as string[]) ?? []).filter(Boolean));
        case "hooks_status":
          return {
            runtime_enabled: true,
            acknowledged_risks: true,
            allow_user_config: true,
            allow_project_config: true,
            user: {
              path: "/profile/config/hooks.json",
              exists: true,
              enabled: true,
              pre_hooks: 2,
              post_hooks: 1,
              error: null,
            },
            project: {
              path: "/profile/project/hooks.json",
              exists: true,
              enabled: true,
              pre_hooks: 1,
              post_hooks: 1,
              error: null,
            },
          };
        case "hooks_validate_config":
          return {
            path: args.path,
            valid: true,
            issues: [],
          };
        case "hooks_preview_test":
          return {
            stage: args.stage,
            hooks: [
              { id: "preflight", command: "echo preflight", enabled: true },
              { id: "archive", command: "echo archive", enabled: true },
            ],
          };
        case "job_start_hooks_test":
          return `hooks-${Date.now()}`;
        case "plugins_inventory":
          return {
            items: [
              {
                kind: "blend",
                id: "blend:smart-seam-v1",
                available: true,
                status: "ok",
                message: "Pinned to verified binary",
                deterministic_ready: true,
                selected_by_project: false,
                capabilities: ["multiband", "seam-cost"],
                tool_ids: ["smartblend"],
                tool_statuses: [
                  {
                    tool_id: "smartblend",
                    configured: true,
                    executable: "/usr/local/bin/smartblend",
                    executable_exists: true,
                    pinned_version: "1.2.0",
                    version_args: ["--version"],
                    reported_version: "1.2.0",
                    verified: true,
                    message: null,
                  },
                ],
              },
              {
                kind: "cpgen",
                id: "cpgen:external-json-v1",
                available: true,
                status: "ok",
                message: "Stable external CP generator",
                deterministic_ready: true,
                selected_by_project: true,
                capabilities: ["json"],
                tool_ids: ["cpgen-cli"],
                tool_statuses: [
                  {
                    tool_id: "cpgen-cli",
                    configured: true,
                    executable: "/usr/local/bin/cpgen-cli",
                    executable_exists: true,
                    pinned_version: "0.9.4",
                    version_args: ["--version"],
                    reported_version: "0.9.4",
                    verified: true,
                    message: null,
                  },
                ],
              },
            ],
          };
        case "adapters_status":
        case "adapters_save_user_config":
          return {
            user_config_path: "/profile/config/adapters.json",
            project_config_path: "/profile/project/adapters.json",
            user_config: clone(
              (args.config as Record<string, unknown>) ?? {
                version: 1,
                allow_nondeterministic: false,
                tools: {
                  smartblend: {
                    executable: "/usr/local/bin/smartblend",
                    pinned_version: "1.2.0",
                    version_args: ["--version"],
                  },
                  "cpgen-cli": {
                    executable: "/usr/local/bin/cpgen-cli",
                    pinned_version: "0.9.4",
                    version_args: ["--version"],
                  },
                },
              },
            ),
            project_versions: {},
            allow_nondeterministic: false,
            ignored_project_settings: [],
          };
        case "plugins_export_inventory_snapshot":
          return {
            out_path: args.out_path,
          };
        case "dialog_open_folder":
          data.dialogs.calls.push({ command: cmd, args });
          return "/profile/roundtrip/layers";
        case "app_take_opened_file":
          return null;
        case "dialog_open_files": {
          data.dialogs.calls.push({ command: cmd, args });
          // Scriptable fake (window.__PANOBELLA_MOCK_DIALOGS__): a preset result
          // (array, or null = scripted cancel) is consumed once; without one the
          // canned synthetic file keeps the picker-driven flows (metadata fix
          // path, imports) exercisable in the browser harness.
          const nextOpen = data.dialogs.nextOpen;
          data.dialogs.nextOpen = undefined;
          if (nextOpen !== undefined) return nextOpen;
          return ["/profile/out/pano-final.png"];
        }
        case "dialog_save_file": {
          data.dialogs.calls.push({ command: cmd, args });
          // One-shot scripted result first (null = cancel); otherwise a
          // deterministic synthetic path so save flows (batch queues, manifests,
          // exports) stay exercisable in the browser.
          const nextSave = data.dialogs.nextSave;
          data.dialogs.nextSave = undefined;
          if (nextSave !== undefined) return nextSave;
          dialogSaveCounter += 1;
          const defaultPath = args.default_path == null ? "" : String(args.default_path);
          const dir = defaultPath.includes("/")
            ? defaultPath.slice(0, defaultPath.lastIndexOf("/"))
            : "/profile/batch";
          const filters = Array.isArray(args.filters)
            ? (args.filters as { extensions?: string[] }[])
            : [];
          const extension = filters[0]?.extensions?.[0] ?? "json";
          return `${dir}/saved-${dialogSaveCounter}.${extension}`;
        }
        case "read_text_file":
          return '{\n  "profile_harness": true,\n  "note": "Synthetic file contents for diagnostics preview"\n}';
        case "cache_prune":
          return {
            cache_dir: "/profile/cache",
            total_bytes: 1610612736,
            bytes_by_namespace: {
              preview: 536870912,
              render: 751619276,
              masks: 322122548,
            },
          };
        case "cache_repair":
          return {
            report: { corrupt: [], missing_meta: 0 },
            recomputed_preview: true,
          };
        case "metadata_fix_preview":
        case "metadata_fix_apply":
          return createMetadataFixPreview(String(args.path ?? ""), args);
        case "cp_assistant_analyze":
          return createControlPointAssistantReport(data.state);
        case "load_image_preview":
        case "mask_get_overlay":
        case "mask_suggest_deghost_exclude_get_overlay":
        case "mask_suggest_semantic_get_overlay":
        case "mask_suggest_semantic_plugin_ids":
          break;
        case "project_estimate_response_curve":
          return createResponseCurveEstimate(data.state, String(args.bracket_id ?? ""));
        case "vignetting_get_preview":
          // A synthetic vignetting-curve plot (black grid, yellow
          // curve) matching the panel's plot style — the desktop command renders
          // the real fitted curve from the lens group's vignetting params.
          return {
            png_base64: createVignettingCurvePngBase64(),
          };
        case "calibration_solve_lens_group":
          return {
            analysis: {
              recommendation: {
                status: "ok",
                message: "Profile harness synthetic calibration preview.",
              },
              metrics: {
                mean_reprojection_error_px: 0.82,
                rms_reprojection_error_px: 1.04,
                coverage: { min: 0.68, mean: 0.9 },
              },
            },
            before_params: { fx: 1900, fy: 1900, k1: -0.02 },
            profile_preview: {
              id: "calib-preview",
              name: `Preview ${String(args.lens_group_id ?? "lens-group")}`,
              source: "browser-mock",
              kind: "opencv_fisheye",
              params: { fx: 1912, fy: 1910, k1: -0.018, k2: 0.001 },
            },
          };
        case "calibration_save_profile": {
          const profileId = `profile-${(data.state.project.lens_profiles?.length ?? 0) + 1}`;
          data.state = markDirty({
            ...data.state,
            project: {
              ...data.state.project,
              lens_profiles: [
                ...(data.state.project.lens_profiles ?? []),
                {
                  id: profileId,
                  name: String(args.name ?? "Calibrated profile"),
                  source: "browser-mock",
                  kind: "opencv_fisheye",
                  params: { fx: 1912, fy: 1910, k1: -0.018, k2: 0.001 },
                },
              ],
            },
          });
          return {
            state: clone(data.state),
            profile_id: profileId,
          };
        }
        case "project_append_project":
          data.state = markDirty(data.state);
          return {
            report: { appended: 6, source_path: args.path ?? "/profile/append.panobella.json" },
            state: clone(data.state),
          };
        case "project_apply_recipe_file":
        case "project_apply_builtin_recipe":
          data.state = markDirty(data.state);
          return {
            recipe_id:
              cmd === "project_apply_recipe_file"
                ? String(args.recipe_path ?? "recipe-file")
                : String(args.recipe_id ?? "builtin"),
            changed: ["photometric", "output"],
            state: clone(data.state),
          };
        case "project_get_source_pixel":
          return [768, 512];
        case "project_detail_to_base_coord":
          return [Number(args.x ?? 0), Number(args.y ?? 0)];
        case "project_get_wdir_at_uv":
          return [0, 0, 1];
        case "project_wdir_to_yaw_pitch":
          return [0, 0];
        case "project_lens_profile_apply_to_lens_group": {
          // Approximate the backend apply: bind the picked profile to the group
          // and return the full project state (the panel applies it wholesale;
          // a missing handler used to blank the harness session).
          const lensGroupId = String(args.lens_group_id ?? "");
          const profileId = String(args.profile_id ?? "");
          return updateProjectState(data, (state) =>
            markDirty({
              ...state,
              project: {
                ...state.project,
                lens_profile_bindings: {
                  ...state.project.lens_profile_bindings,
                  [lensGroupId]: { profile_id: profileId, locked: Boolean(args.locked) },
                },
              },
            }),
          );
        }
        case "project_lens_db_auto_match":
          return createLensDbAutoMatchResponse();
        case "project_lens_db_prepare_save":
          return {
            global_db_path: "/profile/config/lens-db.json",
            preview: {
              target: {
                mode: "create_variant",
                entry_stable_id: "sony-fe-24-70-f28-gm2",
                variant_stable_id: "24mm-browser-mock",
              },
              diffs: [{ field_path: "variants[24mm].k1", before: -0.02, after: -0.018 }],
              compatibility: {
                matching_project_ids: [PROFILE_PROJECT_PATH],
                matching_lens_group_ids: ["lens-group-0"],
                matching_image_ids: [0, 12, 24],
              },
              will_create_backup: true,
              backup_id: "backup-001",
            },
          };
        case "project_lens_db_commit_save":
          return {
            global_db_path: "/profile/config/lens-db.json",
            backups: 1,
          };
        case "lens_db_list":
          return {
            global_db_path: "/profile/config/lens-db.json",
            entries: clone(data.lensDb.entries),
            backups: data.lensDb.backups,
          };
        case "lens_db_add_entry": {
          let suffix = data.lensDb.entries.length + 1;
          let stableId = `new-lens-${suffix}`;
          while (data.lensDb.entries.some((entry) => entry.stable_id === stableId)) {
            suffix += 1;
            stableId = `new-lens-${suffix}`;
          }
          data.lensDb.entries = [
            ...data.lensDb.entries,
            {
              stable_id: stableId,
              display_name: `New lens ${suffix}`,
              camera_make: null,
              camera_model: "Unknown camera",
              lens_model: "Unknown lens",
              variants: [
                {
                  stable_id: "default",
                  label: null,
                  key: { focal_length_mm: null },
                  params: {
                    fx: 3200,
                    fy: 3200,
                    cx: 2047.5,
                    cy: 1365.5,
                    k1: 0,
                    k2: 0,
                    k3: 0,
                    p1: 0,
                    p2: 0,
                  },
                },
              ],
            },
          ];
          return {
            global_db_path: "/profile/config/lens-db.json",
            entry_stable_id: stableId,
            backups: data.lensDb.backups,
          };
        }
        case "lens_db_delete": {
          const deleteId = String(args.entry_stable_id ?? "");
          const entry = data.lensDb.entries.find((candidate) => candidate.stable_id === deleteId);
          if (!entry) throw new Error(`lens DB entry not found: ${deleteId}`);
          data.lensDb.entries = data.lensDb.entries.filter(
            (candidate) => candidate.stable_id !== deleteId,
          );
          data.lensDb.backups += entry.variants.length;
          return {
            global_db_path: "/profile/config/lens-db.json",
            backups: data.lensDb.backups,
          };
        }
        // ---- Camera Database over the camera-sensor store ----
        case "camera_db_list":
          return {
            global_db_path: "/profile/config/camera_sensor_db.json",
            entries: clone(data.cameraDb.entries),
          };
        case "camera_db_add": {
          const make = String(args.make ?? "").trim();
          const model = String(args.model ?? "").trim();
          const diagonal = Number(args.sensor_diagonal_mm ?? 0);
          if (!make || !model) throw new Error("camera make and model are required");
          if (!Number.isFinite(diagonal) || diagonal <= 0) {
            throw new Error("sensor_diagonal_mm must be finite and > 0");
          }
          const base = `${make}:${model}`.toLowerCase().replace(/\s+/g, "-");
          let suffix = data.cameraDb.entries.length + 1;
          let stableId = base;
          while (data.cameraDb.entries.some((entry) => entry.stable_id === stableId)) {
            suffix += 1;
            stableId = `${base}-${suffix}`;
          }
          data.cameraDb.entries = [
            ...data.cameraDb.entries,
            {
              stable_id: stableId,
              make,
              model,
              sensor_diagonal_mm: diagonal,
              origin: "user",
              source: null,
            },
          ];
          return {
            global_db_path: "/profile/config/camera_sensor_db.json",
            entries: clone(data.cameraDb.entries),
          };
        }
        case "camera_db_remove": {
          const removeId = String(args.stable_id ?? "");
          const entry = data.cameraDb.entries.find((candidate) => candidate.stable_id === removeId);
          if (!entry) throw new Error(`camera DB entry not found: ${removeId}`);
          if (entry.origin === "factory") {
            // Mirror the backend: removals only ever touch the user store.
            throw new Error(`camera DB entry not found: ${removeId}`);
          }
          data.cameraDb.entries = data.cameraDb.entries.filter(
            (candidate) => candidate.stable_id !== removeId,
          );
          return {
            global_db_path: "/profile/config/camera_sensor_db.json",
            entries: clone(data.cameraDb.entries),
          };
        }
        case "batch_builder_plan":
          return createBatchBuilderPlan(
            String(args.input_dir ?? "/profile/import"),
            String(args.pattern ?? "*.jpg"),
            Boolean(args.recursive),
            (args.config as Record<string, unknown>) ?? {},
          );
        case "batch_builder_manifest_read":
          return createBatchBuilderPlan("/profile/import", "*.jpg", true, { version: 1 });
        case "batch_builder_manifest_write":
          return null;
        case "batch_builder_create_batch_list":
          return {
            version: 1,
            state_path: String(args.state_path ?? "/profile/generated.batch.json"),
            output_dir: String(args.output_dir ?? "/profile/generated-batch"),
            jobs: 2,
            summary_path: "/profile/generated-batch/summary.json",
          };
        case "project_export_ptgui":
          return String(args.path ?? "/profile/panorama.pts");
        case "project_save_as_template":
          return `/profile/templates/${String(args.name ?? "template")}.json`;
        case "project_reset_alignment": {
          // Mirror the backend: drop the stored solution, keep control points.
          data.state = { ...data.state };
          const project = { ...data.state.project };
          delete (project as Record<string, unknown>).camera_solution;
          data.state = { ...data.state, project: project as typeof data.state.project };
          return clone(data.state);
        }
        case "project_reload_images": {
          // Mirror the backend: drop content hashes (forces re-hash + re-render
          // of previews) and mark dirty. solution_stale flips via derivation.
          data.state = {
            ...data.state,
            dirty: true,
            solution_stale: true,
            project: {
              ...data.state.project,
              images: data.state.project.images.map((image) => ({
                ...image,
                image: {
                  ...image.image,
                  content_hash: null,
                  hash_mtime: null,
                },
              })),
            },
          };
          return clone(data.state);
        }
        case "crash_reports_recent":
          return [];
        case "crash_report_read":
          throw new Error("no such crash report");
        case "grid_inspect":
          return {
            has_solution: !!data.state.project.camera_solution,
            rows: [],
          };
        case "project_snap_poses_to_grid":
          // The mock project has no solved poses to snap; the real backend
          // detects the grid, moves poses within tolerance and pushes an undo
          // entry. Mirrors the response envelope.
          return { state: data.state, snapped: 0 };
        case "project_set_stitch_mode": {
          // The PlanarMosaic suggestion's offered
          // action. Mirrors the real command's envelope (full ProjectStateResponse
          // with the flipped mode + dirty flag).
          const raw = String(args.stitch_mode ?? "panorama");
          const mode: StitchMode =
            raw === "planar_mosaic" ||
            raw === "planar-mosaic" ||
            raw === "mosaic" ||
            raw === "collage"
              ? "planar_mosaic"
              : "panorama";
          data.state = {
            ...data.state,
            dirty: true,
            project: { ...data.state.project, stitch_mode: mode },
          };
          return clone(data.state);
        }
        case "job_cancel":
          data.jobs = data.jobs.map((job) =>
            job.id === String(args.job_id)
              ? { ...job, status: "canceled", message: "Canceled from profile harness" }
              : job,
          );
          return null;
        case "job_start_align":
        case "job_start_create":
        case "job_start_snapshot":
        case "job_start_export_bottom_face":
        case "job_start_external_tools_handoff": {
          // Real backend job kinds (src-tauri/src/commands/jobs.rs start_job) so
          // the TS filters (jobKinds.ts, the progress dialog) match.
          const kind = cmd === "job_start_align" ? "align_images" : "create_panorama";
          const synthetic = createSyntheticJob(kind, data.jobs);
          data.jobs = [synthetic, ...data.jobs];
          // The create job's result reports the picked main-output format's
          // extension (the real backend honors it; the mock used to always
          // claim .jpg) and the individual-layers bundle dir when requested
          // (the real backend writes <stem>_layers/ next to the output).
          const resultJson =
            cmd === "job_start_create"
              ? JSON.stringify({
                  ...PROFILE_JOB_RESULT,
                  output_path: `/profile/out/pano-final.${
                    args.format === "jpeg"
                      ? "jpg"
                      : args.format === "tiff"
                        ? "tif"
                        : args.format === "exr"
                          ? "exr"
                          : args.format === "jxl" || args.format === "jxl16"
                            ? "jxl"
                            : args.format === "jp2" ||
                                args.format === "psd" ||
                                args.format === "psb"
                              ? args.format
                              : "png"
                  }`,
                  layers_dir: args.individual_layers ? "/profile/out/pano-final_layers" : null,
                })
              : JSON.stringify({
                  ...PROFILE_JOB_RESULT,
                  // The real align job result carries
                  // the structured PlanarMosaic suggestion + the solve's mean
                  // reprojection error (so the shell never string-matches
                  // run-report warnings).
                  poor_fit: poorFitSeed,
                  mean_reprojection_error_px: poorFitSeed ? 6.27 : 1.2,
                  unplaced: [],
                });
          data.jobDetails[synthetic.id] = {
            job: synthetic,
            logs: [
              { ts: synthetic.started_at, level: "info", message: "Queued from profile harness" },
            ],
            result_json: resultJson,
          };
          return synthetic.id;
        }
        default:
          break;
      }

      const seamMutation = handleSeamConstraintMutation(cmd, args, data);
      if (seamMutation !== undefined) {
        return seamMutation;
      }

      const maskMutation = handleMaskMutation(cmd, args, data);
      if (maskMutation !== undefined) {
        return maskMutation;
      }

      const editorMutation = handleEditorMutation(cmd, args, data);
      if (editorMutation !== undefined) {
        return editorMutation;
      }

      const projectMutation = handleProjectMutation(cmd, args, data);
      if (projectMutation !== undefined) {
        return projectMutation;
      }

      const batchMutation = handleBatchMutation(cmd, args, data);
      if (batchMutation !== undefined) {
        return batchMutation;
      }

      console.warn(`[browser-mock] no mock registered for command ${cmd}`);
      return null;
    }),
    { shouldMockEvents: true },
  );
  picture?.show();

  window.__PANOBELLA_PROFILE__ = {
    scenario,
    selectedTab,
    imageCount: data.state.project.images.length,
    jobCount: data.jobs.length,
  };

  // Scriptable fake file dialogs for e2e: preset the next
  // open/save result and assert on the captured traffic. The fake reads and
  // writes the same dialog state the mockIPC handler consults above, and the
  // mask save/load captures carry the mock's synthesized mask raster so specs
  // can pixel-check what the flow would have written to disk.
  window.__PANOBELLA_MOCK_DIALOGS__ = {
    setNextOpen(paths) {
      data.dialogs.nextOpen = paths;
    },
    setNextSave(path) {
      data.dialogs.nextSave = path;
    },
    setFile(path, pngBase64) {
      data.dialogs.files.set(path, pngBase64);
    },
    get calls() {
      return data.dialogs.calls;
    },
    get savedMasks() {
      return data.dialogs.savedMasks;
    },
    get loadedMasks() {
      return data.dialogs.loadedMasks;
    },
    reset() {
      data.dialogs.nextOpen = undefined;
      data.dialogs.nextSave = undefined;
      data.dialogs.files.clear();
      data.dialogs.calls.length = 0;
      data.dialogs.savedMasks.length = 0;
      data.dialogs.loadedMasks.length = 0;
    },
  };
}
