import type {
  ParsedJobResult,
  RawJobResult,
  RunReport,
} from "./types";

export function parseJobResult(resultJson: string | null): ParsedJobResult | null {
  if (!resultJson) {
    return null;
  }
  try {
    const parsed = JSON.parse(resultJson) as RawJobResult;
    const runReport = parsed.run_report_json
      ? (JSON.parse(parsed.run_report_json) as RunReport)
      : null;
    const warp = runReport?.gpu?.warp_sampling ?? null;
    const timingsStages = runReport?.timings_ms?.stages ?? null;
    const pipeline = runReport?.pipeline ?? null;
    return {
      outputPath: parsed.output_path ?? null,
      runReportJsonText: parsed.run_report_json ?? null,
      gpu: warp,
      timingsStages,
      pipeline,
      postProcess: runReport?.post_process ?? null,
      pluginRuns: Array.isArray(runReport?.plugin_runs) ? runReport.plugin_runs : null,
      suggestPlanarMosaic: parsed.suggest_planar_mosaic === true,
      meanReprojectionErrorPx:
        typeof parsed.mean_reprojection_error_px === "number" &&
        Number.isFinite(parsed.mean_reprojection_error_px)
          ? parsed.mean_reprojection_error_px
          : null,
      hooks:
        parsed.hooks ??
        (parsed.events || parsed.out_dir
          ? {
              version: 1,
              stage: parsed.stage ?? null,
              artifacts_dir: parsed.out_dir ?? null,
              events: parsed.events ?? null,
              preview: Array.isArray(parsed.preview) ? parsed.preview : null,
            }
          : null),
    } satisfies ParsedJobResult;
  } catch {
    return null;
  }
}
