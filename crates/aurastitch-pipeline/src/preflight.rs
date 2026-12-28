use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightIssue {
    pub id: String,
    pub severity: PreflightSeverity,
    pub message: String,
    pub remediation: String,
    #[serde(default)]
    pub auto_fix_suggestion: Option<String>,
    #[serde(default)]
    pub can_proceed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PreflightReport {
    #[serde(default)]
    pub issues: Vec<PreflightIssue>,
}

impl PreflightReport {
    pub fn has_errors(&self) -> bool {
        self.issues
            .iter()
            .any(|i| matches!(i.severity, PreflightSeverity::Error))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreflightOperation {
    Align,
    RenderPreview,
    RenderFinal,
}

#[cfg(unix)]
fn available_bytes(dir: &Path) -> Option<u64> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt as _};
    let c = CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c.as_ptr(), &mut s as *mut libc::statvfs) };
    if rc != 0 {
        return None;
    }
    let bsize = s.f_frsize as u64;
    let bavail = s.f_bavail as u64;
    Some(bsize.saturating_mul(bavail))
}

#[cfg(not(unix))]
fn available_bytes(_dir: &Path) -> Option<u64> {
    None
}

pub fn estimate_output_bytes(project: &aurastitch_project::AuraProjectV1) -> u64 {
    let (w, h) = project.editor.output_size();
    let px = (w as u64).saturating_mul(h as u64);
    // Conservative-ish estimate by format.
    match project.output.format.as_str() {
        "exr" | "tiff32f" | "dng" => px.saturating_mul(12),
        "tiff16f" => px.saturating_mul(6),
        "tiff16" => px.saturating_mul(6),
        _ => px.saturating_mul(4),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FinalRenderStoragePaths<'a> {
    pub output_path: &'a Path,
    pub cache_dir: Option<&'a Path>,
    pub scratch_dir: Option<&'a Path>,
}

fn nearest_existing_dir(path: &Path) -> Option<std::path::PathBuf> {
    let mut cur = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent().unwrap_or(path).to_path_buf()
    };
    loop {
        if cur.is_dir() {
            return Some(cur);
        }
        if !cur.pop() {
            return None;
        }
    }
}

fn disk_space_issue_with_probe<F>(
    id_prefix: &str,
    label: &str,
    out_path_or_dir: &Path,
    required_bytes: u64,
    probe: F,
) -> Option<PreflightIssue>
where
    F: Fn(&Path) -> Option<u64>,
{
    let dir = nearest_existing_dir(out_path_or_dir)?;
    let avail = probe(&dir)?;
    // Require a safety margin; writing can need temp space.
    let recommended = required_bytes.saturating_mul(2);
    if avail < required_bytes {
        Some(PreflightIssue {
            id: format!("{id_prefix}_unavailable"),
            severity: PreflightSeverity::Error,
            message: format!(
                "Not enough space in {label}: ~{} MB available; estimated requirement ~{} MB.",
                avail / (1024 * 1024),
                required_bytes / (1024 * 1024)
            ),
            remediation: format!("Free disk space or choose a different {label} before retrying."),
            auto_fix_suggestion: None,
            can_proceed: false,
        })
    } else if avail < recommended {
        Some(PreflightIssue {
            id: format!("{id_prefix}_tight"),
            severity: PreflightSeverity::Warning,
            message: format!(
                "Disk space is tight in {label}: ~{} MB available; recommended >= ~{} MB.",
                avail / (1024 * 1024),
                recommended / (1024 * 1024)
            ),
            remediation: format!(
                "Free disk space in {label} to reduce risk of partial writes or cache churn."
            ),
            auto_fix_suggestion: None,
            can_proceed: true,
        })
    } else {
        None
    }
}

pub fn disk_space_issue(out_path_or_dir: &Path, required_bytes: u64) -> Option<PreflightIssue> {
    disk_space_issue_with_probe(
        "disk_space_output",
        "the output location",
        out_path_or_dir,
        required_bytes,
        available_bytes,
    )
}

pub fn final_render_storage_issues(
    paths: FinalRenderStoragePaths<'_>,
    required_bytes: u64,
) -> Vec<PreflightIssue> {
    final_render_storage_issues_with_probe(paths, required_bytes, available_bytes)
}

fn final_render_storage_issues_with_probe<F>(
    paths: FinalRenderStoragePaths<'_>,
    required_bytes: u64,
    probe: F,
) -> Vec<PreflightIssue>
where
    F: Fn(&Path) -> Option<u64> + Copy,
{
    let mut issues = Vec::new();
    if let Some(issue) = disk_space_issue_with_probe(
        "disk_space_output",
        "the output location",
        paths.output_path,
        required_bytes,
        probe,
    ) {
        issues.push(issue);
    }
    if let Some(dir) = paths.scratch_dir {
        if let Some(issue) = disk_space_issue_with_probe(
            "disk_space_scratch",
            "the scratch directory",
            dir,
            required_bytes,
            probe,
        ) {
            issues.push(issue);
        }
    }
    if let Some(dir) = paths.cache_dir {
        if let Some(issue) = disk_space_issue_with_probe(
            "disk_space_cache",
            "the cache directory",
            dir,
            required_bytes,
            probe,
        ) {
            issues.push(issue);
        }
    }
    issues
}

fn resolve_project_path(project_dir: &Path, p: &Path) -> std::path::PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        project_dir.join(p)
    }
}

fn enabled_image_indices(project: &aurastitch_project::AuraProjectV1) -> Vec<u32> {
    project
        .images
        .iter()
        .filter(|i| i.enabled)
        .map(|i| i.id)
        .collect()
}

fn cp_edges(project: &aurastitch_project::AuraProjectV1) -> Vec<(u32, u32)> {
    let Some(cps) = project.control_points.as_ref() else {
        return Vec::new();
    };
    let enabled: BTreeSet<u32> = enabled_image_indices(project).into_iter().collect();
    let mut edges = Vec::new();

    match cps {
        aurastitch_core::control_points::ControlPoints::V1(v1) => {
            for cp in &v1.points {
                if cp.enabled == Some(false) {
                    continue;
                }
                if enabled.contains(&cp.image_i) && enabled.contains(&cp.image_j) {
                    edges.push((cp.image_i, cp.image_j));
                }
            }
        }
        aurastitch_core::control_points::ControlPoints::V2(v2) => {
            // V2 stores points that link by id.
            let id_map = super::image_id_map_from_project(project);
            let mut pts: std::collections::BTreeMap<String, (Option<u32>, bool)> =
                std::collections::BTreeMap::new();
            for p in &v2.points {
                let idx = p.image.resolve_index(Some(&id_map));
                let en = p.enabled != Some(false);
                pts.insert(p.id.clone(), (idx, en));
            }
            for p in &v2.points {
                if p.enabled == Some(false) {
                    continue;
                }
                let Some(link) = p.linked_to.as_ref() else {
                    continue;
                };
                let Some((i, en_i)) = pts.get(&p.id).copied() else {
                    continue;
                };
                let Some((j, en_j)) = pts.get(link).copied() else {
                    continue;
                };
                if !en_i || !en_j {
                    continue;
                }
                let (Some(i), Some(j)) = (i, j) else {
                    // If either endpoint cannot be resolved to an index, skip it. Coercing to 0
                    // can incorrectly mark a graph as connected.
                    continue;
                };
                if enabled.contains(&i) && enabled.contains(&j) && i != j {
                    edges.push((i, j));
                }
            }
        }
    }

    edges
}

pub(crate) fn components(n: usize, edges: &[(u32, u32)]) -> u32 {
    if n == 0 {
        return 0;
    }
    let mut adj: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
    for &(a, b) in edges {
        let i = a as usize;
        let j = b as usize;
        if i < n && j < n {
            adj[i].insert(j);
            adj[j].insert(i);
        }
    }
    let mut visited = vec![false; n];
    let mut comps = 0u32;
    for i in 0..n {
        if visited[i] {
            continue;
        }
        comps += 1;
        let mut q = std::collections::VecDeque::new();
        q.push_back(i);
        visited[i] = true;
        while let Some(u) = q.pop_front() {
            for &v in &adj[u] {
                if !visited[v] {
                    visited[v] = true;
                    q.push_back(v);
                }
            }
        }
    }
    comps
}

pub fn run_preflight(
    op: PreflightOperation,
    project_path: &Path,
    project: &aurastitch_project::AuraProjectV1,
    gpu_requested: bool,
) -> PreflightReport {
    let mut report = PreflightReport::default();
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    let enabled = enabled_image_indices(project);

    if matches!(
        op,
        PreflightOperation::Align
            | PreflightOperation::RenderPreview
            | PreflightOperation::RenderFinal
    ) && enabled.len() < 2
    {
        report.issues.push(PreflightIssue {
            id: "not_enough_inputs".to_string(),
            severity: PreflightSeverity::Error,
            message: "Need at least 2 enabled images.".to_string(),
            remediation: "Enable at least two images (or add more images to the project)."
                .to_string(),
            auto_fix_suggestion: None,
            can_proceed: false,
        });
    }

    // Missing inputs.
    for img in &project.images {
        if !img.enabled {
            continue;
        }
        let abs = resolve_project_path(project_dir, &img.image.path);
        if !abs.is_file() {
            report.issues.push(PreflightIssue {
                id: format!("missing_input:{}", img.id),
                severity: PreflightSeverity::Error,
                message: format!("Missing input image {}: {}", img.id, abs.display()),
                remediation: "Relink the missing file (or restore it) and retry.".to_string(),
                auto_fix_suggestion: None,
                can_proceed: false,
            });
        }
    }

    // Stereo workflow validation + guardrails.
    if let Some(st) = project.stereo.as_ref().filter(|s| s.enabled) {
        if let Err(e) = st.validate_basic(project) {
            report.issues.push(PreflightIssue {
                id: "stereo_invalid".to_string(),
                severity: PreflightSeverity::Error,
                message: format!("Invalid stereo configuration: {e}"),
                remediation: "Fix project.stereo and project.rig (left/right slots must exist and be assigned for each instance).".to_string(),
                auto_fix_suggestion: None,
                can_proceed: false,
            });
        } else {
            // Warn on likely-uncomfortable baseline/disparity.
            let b = st.baseline_m as f64;
            if b.is_finite() {
                if b > 0.09 {
                    report.issues.push(PreflightIssue {
                        id: "stereo_baseline_large".to_string(),
                        severity: PreflightSeverity::Warning,
                        message: format!(
                            "Stereo baseline is large ({:.1} mm). This may cause uncomfortable disparity.",
                            b * 1000.0
                        ),
                        remediation: "Use a smaller baseline (typical IPD ~64mm) or increase convergence distance.".to_string(),
                        auto_fix_suggestion: Some("Set project.stereo.baseline_m to 0.064".to_string()),
                        can_proceed: true,
                    });
                }

                let (out_w, _out_h) = project.editor.output_size();
                if out_w > 0 {
                    let yaw_disp_deg = match st.convergence.mode.as_str() {
                        "toe_in" => {
                            if let Some(yaw) = st.convergence.yaw_offset_deg {
                                (2.0 * yaw as f64).max(0.0)
                            } else if let Some(distance) = st.convergence.distance_m {
                                let d = (distance as f64).max(1e-9);
                                2.0 * (0.5 * b / d).atan().to_degrees()
                            } else {
                                2.0 * (0.5 * b).atan().to_degrees()
                            }
                        }
                        _ => 2.0 * (0.5 * b).atan().to_degrees(),
                    };
                    let px_disp = yaw_disp_deg * (out_w as f64) / 360.0;
                    if px_disp > 200.0 {
                        report.issues.push(PreflightIssue {
                            id: "stereo_disparity_large".to_string(),
                            severity: PreflightSeverity::Warning,
                            message: format!(
                                "Estimated stereo disparity is high (~{:.0}px at the viewpoint plane).",
                                px_disp
                            ),
                            remediation: "Reduce baseline, increase convergence distance, or render at a smaller output width for review.".to_string(),
                            auto_fix_suggestion: None,
                            can_proceed: true,
                        });
                    }
                }
            }

            if !st.lock_seams_across_eyes {
                report.issues.push(PreflightIssue {
                    id: "stereo_seams_unlocked".to_string(),
                    severity: PreflightSeverity::Info,
                    message: "Stereo seam locking is disabled (eyes may choose different seams).".to_string(),
                    remediation: "Enable project.stereo.lock_seams_across_eyes to keep seam boundaries consistent across eyes.".to_string(),
                    auto_fix_suggestion: Some("Set project.stereo.lock_seams_across_eyes=true".to_string()),
                    can_proceed: true,
                });
            }
        }
    }

    // Disconnected match graph (based on control points connectivity).
    if enabled.len() >= 2 {
        let edges = cp_edges(project);
        // Count connected components among enabled images only.
        let mut id_to_local: std::collections::BTreeMap<u32, usize> =
            std::collections::BTreeMap::new();
        for (li, id) in enabled.iter().enumerate() {
            id_to_local.insert(*id, li);
        }
        let mut local_edges: Vec<(u32, u32)> = Vec::new();
        for (a, b) in edges {
            let (Some(la), Some(lb)) = (id_to_local.get(&a), id_to_local.get(&b)) else {
                continue;
            };
            if la != lb {
                local_edges.push((*la as u32, *lb as u32));
            }
        }
        let comps = components(enabled.len(), &local_edges);
        if comps > 1 {
            report.issues.push(PreflightIssue {
                id: "disconnected_match_graph".to_string(),
                severity: PreflightSeverity::Warning,
                message: format!(
                    "Control-point graph is disconnected ({} components).",
                    comps
                ),
                remediation: "Add control points to connect the groups, or disable images that do not belong to this panorama.".to_string(),
                auto_fix_suggestion: Some(
                    "Safe suggestion: disable images with zero connections, then retry alignment.".to_string(),
                ),
                can_proceed: true,
            });
        }
    }

    // Inconsistent scale hint (based on EXIF focal length).
    // This commonly manifests as poor alignment when users accidentally mix zoom levels or
    // heterogeneous captures.
    if matches!(
        op,
        PreflightOperation::Align
            | PreflightOperation::RenderPreview
            | PreflightOperation::RenderFinal
    ) && enabled.len() >= 2
    {
        let mut focals: Vec<f64> = Vec::new();
        for img in &project.images {
            if !img.enabled {
                continue;
            }
            let Some(exif) = img.exif.as_ref() else {
                continue;
            };
            let v = exif.focal_length_35mm.or(exif.focal_length_mm);
            let Some(f) = v else {
                continue;
            };
            if f.is_finite() && f > 0.0 {
                focals.push(f);
            }
        }
        if focals.len() >= 2 {
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for f in &focals {
                min = min.min(*f);
                max = max.max(*f);
            }
            if min.is_finite() && max.is_finite() && min > 0.0 {
                let ratio = max / min;
                if ratio > 1.15 {
                    report.issues.push(PreflightIssue {
                        id: "inconsistent_scale".to_string(),
                        severity: PreflightSeverity::Warning,
                        message: format!(
                            "Inputs may have inconsistent scale (focal length ratio {:.2}x).",
                            ratio
                        ),
                        remediation: "Ensure all images were captured with the same focal length/zoom, or group by lens/focal length and stitch separately. If this is intentional, consider adding manual control points and enabling lens optimization.".to_string(),
                        auto_fix_suggestion: None,
                        can_proceed: true,
                    });
                }
            }
        }
    }

    // Incompatible settings: GPU requested but not compiled.
    if gpu_requested && !cfg!(feature = "gpu") {
        report.issues.push(PreflightIssue {
            id: "gpu_not_supported".to_string(),
            severity: PreflightSeverity::Warning,
            message: "GPU mode requested, but this build does not include GPU support.".to_string(),
            remediation: "Disable GPU mode or rebuild with the `gpu` feature.".to_string(),
            auto_fix_suggestion: Some("Turn GPU mode off and retry.".to_string()),
            can_proceed: true,
        });
    }

    // Very large outputs tend to fail late; warn early.
    if matches!(op, PreflightOperation::RenderFinal) {
        let (w, h) = project.editor.output_size();
        let px = (w as u64).saturating_mul(h as u64);
        if px > 20000u64.saturating_mul(20000) {
            report.issues.push(PreflightIssue {
                id: "very_large_output".to_string(),
                severity: PreflightSeverity::Warning,
                message: format!("Very large output size: {w}x{h} ({} MP)", px / 1_000_000),
                remediation: "Consider reducing output size for a first pass, then increase once alignment is confirmed.".to_string(),
                auto_fix_suggestion: Some("Temporarily reduce output_width/output_height.".to_string()),
                can_proceed: true,
            });
        }

        // HDR workflow UX clarity: warn if HDR merge is enabled but output is LDR.
        // This is allowed (tone mapping produces SDR), but it's a common accidental setting.
        if project.photometric.hdr_workflow == aurastitch_core::hdr::HdrWorkflow::MergeToHdr {
            let fmt = project.output.format.to_ascii_lowercase();
            let is_hdr_format = matches!(fmt.as_str(), "exr" | "tiff16f" | "tiff32f" | "dng");
            if !is_hdr_format {
                report.issues.push(PreflightIssue {
                    id: "hdr_merge_outputs_sdr".to_string(),
                    severity: PreflightSeverity::Warning,
                    message: format!(
                        "HDR workflow is 'merge_to_hdr' but output.format='{fmt}' is SDR/8-16 bit."
                    ),
                        remediation: "If you intended an HDR export, choose output.format='exr', 'tiff16f', 'tiff32f', or 'dng'. If you intended SDR, this is fine (tone mapping is applied as a view transform).".to_string(),
                    auto_fix_suggestion: Some("Set output.format to exr, tiff16f, tiff32f, or dng for HDR export.".to_string()),
                    can_proceed: true,
                });
            }
        }

        // Blend-then-merge remnant (HDR blend planes + merge using): the
        // same early gates the project validation enforces on the persisted
        // schema, surfaced here so the create flow fails before render time.
        if project.output.hdr_blend_planes && project.output.format.eq_ignore_ascii_case("dng") {
            report.issues.push(PreflightIssue {
                id: "hdr_blend_planes_dng".to_string(),
                severity: PreflightSeverity::Error,
                message: "HDR blend planes are not available for DNG output.".to_string(),
                remediation: "Use a TIFF-family or EXR output format for HDR blend planes."
                    .to_string(),
                auto_fix_suggestion: Some("Set output.format to 'tiff' or 'exr'.".to_string()),
                can_proceed: false,
            });
        }
        if let Some(mode) = project.photometric.hdr_merge_using {
            if !project.output.hdr_blend_planes {
                report.issues.push(PreflightIssue {
                    id: "hdr_merge_using_requires_planes".to_string(),
                    severity: PreflightSeverity::Error,
                    message:
                        "photometric.hdr_merge_using is set but output.hdr_blend_planes is off; \
                         there are no HDR blend planes to merge."
                            .to_string(),
                    remediation:
                        "Enable output.hdr_blend_planes, or clear photometric.hdr_merge_using."
                            .to_string(),
                    auto_fix_suggestion: Some("Enable output.hdr_blend_planes.".to_string()),
                    can_proceed: false,
                });
            }
            if project.photometric.hdr_workflow != aurastitch_core::hdr::HdrWorkflow::None {
                report.issues.push(PreflightIssue {
                    id: "hdr_merge_using_conflicts_with_workflow".to_string(),
                    severity: PreflightSeverity::Error,
                    message: format!(
                        "photometric.hdr_merge_using (blend-then-merge) conflicts with \
                         photometric.hdr_workflow='{:?}' (merge-then-blend).",
                        project.photometric.hdr_workflow
                    ),
                    remediation: "Set photometric.hdr_workflow to 'none' when merging blend \
                         planes, or clear photometric.hdr_merge_using."
                        .to_string(),
                    auto_fix_suggestion: Some(
                        "Set photometric.hdr_workflow to 'none'.".to_string(),
                    ),
                    can_proceed: false,
                });
            }
            // The merged panorama replaces the main output: True HDR is a
            // scene-linear radiance map and needs a float-capable container
            // (8/16-bit integer output would clip everything above 1.0).
            // Exposure fusion is tone-mapped LDR and fits any format.
            if mode == aurastitch_core::hdr::HdrMergeUsing::TrueHdr {
                let fmt = project.output.format.to_ascii_lowercase();
                let float_capable = matches!(fmt.as_str(), "exr" | "tiff" | "tiff16f" | "tiff32f");
                if !float_capable {
                    report.issues.push(PreflightIssue {
                        id: "hdr_merge_true_hdr_requires_float_output".to_string(),
                        severity: PreflightSeverity::Error,
                        message: format!(
                            "HDR merge using 'true_hdr' produces a float radiance panorama, \
                             but output.format='{fmt}' is a low-dynamic-range container."
                        ),
                        remediation: "Set output.format to 'exr' or 'tiff', or use \
                             photometric.hdr_merge_using='exposure_fusion' for LDR output."
                            .to_string(),
                        auto_fix_suggestion: Some("Set output.format to 'tiff'.".to_string()),
                        can_proceed: false,
                    });
                }
            }
        }

        // Float HDR formats are scene-linear; ensure profile settings communicate intent.
        let fmt = project.output.format.to_ascii_lowercase();
        if matches!(fmt.as_str(), "exr" | "tiff16f" | "tiff32f" | "dng") {
            let hdr_req = project.output.requested_hdr_profile();
            let hdr_decision = aurastitch_core::color::resolve_output_profile(
                &hdr_req,
                fmt.as_str(),
                aurastitch_core::color::OutputPixelKind::Hdr,
            );
            let req_norm = hdr_req.trim().to_ascii_lowercase().replace('-', "_");
            if !req_norm.is_empty() && req_norm != "auto" && req_norm != hdr_decision.resolved {
                report.issues.push(PreflightIssue {
                    id: "hdr_output_profile_coerced".to_string(),
                    severity: PreflightSeverity::Info,
                    message: format!(
                        "HDR output.format='{fmt}' requires a linear profile; requested output.hdr_profile='{req_norm}', using '{}' instead.",
                        hdr_decision.resolved
                    ),
                    remediation: "Set output.hdr_profile to a linear profile (linear|linear_display_p3|linear_rec2020|aces_cg|aces2065_1) or 'auto'.".to_string(),
                    auto_fix_suggestion: Some("Set output.hdr_profile to 'linear' (or 'auto').".to_string()),
                    can_proceed: true,
                });
            }
        }
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;

    #[cfg(unix)]
    use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};

    fn project_with_paths(paths: &[(&str, bool)]) -> aurastitch_project::AuraProjectV1 {
        let images: Vec<aurastitch_project::ProjectImageV1> = paths
            .iter()
            .enumerate()
            .map(|(i, (path, enabled))| aurastitch_project::ProjectImageV1 {
                id: i as u32,
                image: aurastitch_project::ImageRef {
                    path: (*path).into(),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,

                source_metadata: None,

                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: *enabled,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
                unplaced: None,
            })
            .collect();

        aurastitch_project::AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images,
            lens_groups: Vec::new(),

            lens_group_camera_overrides: std::collections::BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: aurastitch_project::PhotometricSettingsV1::default(),
            output: aurastitch_project::OutputSettingsV1::default(),
            color_management: aurastitch_project::ColorManagementSettingsV1::default(),
            metadata: aurastitch_project::ProjectMetadataV1::default(),
            metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: aurastitch_project::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        }
    }

    fn touch(dir: &Path, rel: &str) {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, b"").unwrap();
    }

    fn stereo_rig_two_slots_one_instance() -> aurastitch_project::ProjectRigV1 {
        aurastitch_project::ProjectRigV1 {
            version: 1,
            name: "stereo".to_string(),
            slots: vec![
                aurastitch_project::RigSlotV1 {
                    id: "left".to_string(),
                    label: "Left".to_string(),
                    rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation_rig: None,
                    lock_rotation: true,
                    lock_translation: true,
                },
                aurastitch_project::RigSlotV1 {
                    id: "right".to_string(),
                    label: "Right".to_string(),
                    rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation_rig: None,
                    lock_rotation: true,
                    lock_translation: true,
                },
            ],
            instances: vec![aurastitch_project::RigInstanceV1 {
                id: "shot0001".to_string(),
                slots: BTreeMap::from([("left".to_string(), 0u32), ("right".to_string(), 1u32)]),
            }],
        }
    }

    #[test]
    fn preflight_missing_inputs_is_error() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_path = tmp.path().join("p.json");
        let p = project_with_paths(&[("nope1.png", true), ("nope2.png", true)]);
        let r = run_preflight(PreflightOperation::RenderPreview, &proj_path, &p, false);
        assert!(r.has_errors());
        assert!(r.issues.iter().any(|i| i.id.starts_with("missing_input:")));
    }

    #[test]
    fn preflight_not_enough_enabled_images() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_path = tmp.path().join("p.json");
        let p = project_with_paths(&[("a.png", true), ("b.png", false)]);
        let r = run_preflight(PreflightOperation::Align, &proj_path, &p, false);
        assert!(r.has_errors());
        assert!(r.issues.iter().any(|i| i.id == "not_enough_inputs"));
    }

    #[test]
    fn preflight_disconnected_graph_warns() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true), ("c.png", true)]);
        // Create a single edge between a and b, leaving c disconnected.
        p.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: None,
                    image_i: 0,
                    image_j: 1,
                    point_i: [0.0, 0.0],
                    point_j: [1.0, 1.0],
                    enabled: Some(true),
                    weight: None,
                }],
            },
        ));
        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(r.issues.iter().any(|i| i.id == "disconnected_match_graph"));
    }

    #[test]
    fn preflight_inconsistent_scale_warns_when_exif_focal_varies() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.images[0].exif = Some(aurastitch_core::exif::ExifSummary {
            has_exif: true,
            lens_model: None,
            make_name: None,
            model_name: None,
            focal_length_mm: None,
            focal_length_35mm: Some(24.0),
            sensor_width_mm: None,
            sensor_height_mm: None,
            fov_diag_deg_35mm: None,
            fov_horiz_deg_35mm: None,
            white_balance_kelvin: None,
            white_balance_as_shot_neutral: None,
            exposure_time: None,
            f_number: None,
            iso: None,
            orientation: None,
            capture_time: None,
            pano: None,
            capture_pose: None,
            matched_camera_sensor_db: None,
            provenance: Default::default(),
            issues: Vec::new(),
        });
        p.images[1].exif = Some(aurastitch_core::exif::ExifSummary {
            has_exif: true,
            lens_model: None,
            make_name: None,
            model_name: None,
            focal_length_mm: None,
            focal_length_35mm: Some(50.0),
            sensor_width_mm: None,
            sensor_height_mm: None,
            fov_diag_deg_35mm: None,
            fov_horiz_deg_35mm: None,
            white_balance_kelvin: None,
            white_balance_as_shot_neutral: None,
            exposure_time: None,
            f_number: None,
            iso: None,
            orientation: None,
            capture_time: None,
            pano: None,
            capture_pose: None,
            matched_camera_sensor_db: None,
            provenance: Default::default(),
            issues: Vec::new(),
        });
        let r = run_preflight(PreflightOperation::Align, &proj_path, &p, false);
        assert!(r.issues.iter().any(|i| i.id == "inconsistent_scale"));
    }

    #[test]
    fn preflight_gpu_not_supported_warns_when_requested() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_path = tmp.path().join("p.json");
        let p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        let r = run_preflight(PreflightOperation::RenderPreview, &proj_path, &p, true);
        if !cfg!(feature = "gpu") {
            assert!(r.issues.iter().any(|i| i.id == "gpu_not_supported"));
        }
    }

    #[test]
    fn disk_space_issue_triggers_for_huge_request() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let issue = disk_space_issue(dir, u64::MAX / 4);
        // On some platforms we can't query; accept None.
        if cfg!(unix) {
            assert!(issue.is_some());
        }
    }

    #[test]
    fn final_render_storage_issues_error_when_output_space_is_insufficient() {
        let tmp = tempfile::tempdir().unwrap();
        let out_path = tmp.path().join("out/pano.tif");
        let issues = final_render_storage_issues_with_probe(
            FinalRenderStoragePaths {
                output_path: &out_path,
                cache_dir: None,
                scratch_dir: None,
            },
            200,
            |_| Some(100),
        );
        let issue = issues
            .iter()
            .find(|issue| issue.id == "disk_space_output_unavailable");
        assert!(issue.is_some(), "expected output disk space error");
        assert_eq!(issue.unwrap().severity, PreflightSeverity::Error);
        assert!(!issue.unwrap().can_proceed);
    }

    #[test]
    fn final_render_storage_issues_check_scratch_and_cache_locations() {
        let tmp = tempfile::tempdir().unwrap();
        let output_path = tmp.path().join("out/pano.tif");
        let scratch_dir = tmp.path().join("missing/scratch");
        let cache_dir = tmp.path().join("cache");
        let issues = final_render_storage_issues_with_probe(
            FinalRenderStoragePaths {
                output_path: &output_path,
                cache_dir: Some(&cache_dir),
                scratch_dir: Some(&scratch_dir),
            },
            100,
            |dir| {
                if dir.ends_with("cache") {
                    Some(150)
                } else {
                    Some(120)
                }
            },
        );
        assert!(issues
            .iter()
            .any(|issue| issue.id == "disk_space_scratch_tight"));
        assert!(issues
            .iter()
            .any(|issue| issue.id == "disk_space_cache_tight"));
    }

    #[cfg(unix)]
    #[test]
    fn available_bytes_handles_non_utf8_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let subdir = tmp
            .path()
            .join(OsString::from_vec(b"cache-\xFF-fixture".to_vec()));
        if fs::create_dir(&subdir).is_err() {
            // Some Unix filesystems (notably APFS/macOS) reject this byte pattern.
            return;
        }
        assert!(available_bytes(&subdir).is_some());
    }

    #[test]
    fn preflight_v2_unresolved_control_point_does_not_fake_connectivity() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);

        // V2: point A references an unknown image id but links to B (image index 1).
        // Older logic would coerce unknown -> 0 and incorrectly create an edge (0,1).
        p.control_points = Some(aurastitch_core::control_points::ControlPoints::V2(
            aurastitch_core::control_points::ControlPointsV2 {
                version: 2,
                points: vec![
                    aurastitch_core::control_points::ControlPoint2D {
                        id: "A".to_string(),
                        image: aurastitch_core::control_points::ImageRef::Id(
                            "does-not-exist".to_string(),
                        ),
                        x: 0.0,
                        y: 0.0,
                        linked_to: Some("B".to_string()),
                        enabled: Some(true),
                        weight: None,
                    },
                    aurastitch_core::control_points::ControlPoint2D {
                        id: "B".to_string(),
                        image: aurastitch_core::control_points::ImageRef::Index(1),
                        x: 1.0,
                        y: 1.0,
                        linked_to: None,
                        enabled: Some(true),
                        weight: None,
                    },
                ],
            },
        ));

        let r = run_preflight(PreflightOperation::RenderPreview, &proj_path, &p, false);
        assert!(
            r.issues.iter().any(|i| i.id == "disconnected_match_graph"),
            "expected disconnected graph warning"
        );
    }

    #[test]
    fn preflight_hdr_merge_to_hdr_with_sdr_output_warns() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.photometric.hdr_workflow = aurastitch_core::hdr::HdrWorkflow::MergeToHdr;
        p.output.format = "png".to_string();
        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(
            r.issues.iter().any(|i| i.id == "hdr_merge_outputs_sdr"),
            "expected hdr_merge_outputs_sdr warning"
        );
    }

    #[test]
    fn preflight_hdr_blend_planes_dng_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.output.hdr_blend_planes = true;
        p.output.format = "dng".to_string();
        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        let issue = r
            .issues
            .iter()
            .find(|i| i.id == "hdr_blend_planes_dng")
            .expect("expected hdr_blend_planes_dng issue");
        assert_eq!(issue.severity, PreflightSeverity::Error);
        assert!(!issue.can_proceed);
    }

    #[test]
    fn preflight_hdr_merge_using_gates() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_path = tmp.path().join("p.json");

        // Merge using without HDR planes: error.
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.photometric.hdr_merge_using = Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr);
        p.output.format = "tiff".to_string();
        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(
            r.issues
                .iter()
                .any(|i| i.id == "hdr_merge_using_requires_planes"),
            "expected hdr_merge_using_requires_planes error"
        );

        // Merge using with the merge-then-blend workflow: error.
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.output.hdr_blend_planes = true;
        p.output.format = "tiff".to_string();
        p.photometric.hdr_merge_using = Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr);
        p.photometric.hdr_workflow = aurastitch_core::hdr::HdrWorkflow::MergeToHdr;
        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(
            r.issues
                .iter()
                .any(|i| i.id == "hdr_merge_using_conflicts_with_workflow"),
            "expected hdr_merge_using_conflicts_with_workflow error"
        );

        // True HDR into a low-dynamic-range container: error.
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.output.hdr_blend_planes = true;
        p.output.format = "png".to_string();
        p.photometric.hdr_merge_using = Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr);
        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(
            r.issues
                .iter()
                .any(|i| i.id == "hdr_merge_true_hdr_requires_float_output"),
            "expected hdr_merge_true_hdr_requires_float_output error"
        );

        // Exposure fusion is LDR: any format proceeds.
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.output.hdr_blend_planes = true;
        p.output.format = "png".to_string();
        p.photometric.hdr_merge_using = Some(aurastitch_core::hdr::HdrMergeUsing::ExposureFusion);
        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(
            !r.issues.iter().any(|i| {
                i.id.starts_with("hdr_merge_using") || i.id.starts_with("hdr_merge_true_hdr")
            }),
            "exposure fusion into png must not error: {:?}",
            r.issues.iter().map(|i| &i.id).collect::<Vec<_>>()
        );

        // True HDR into TIFF/EXR: no float-container error.
        for fmt in ["tiff", "exr"] {
            let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
            p.output.hdr_blend_planes = true;
            p.output.format = fmt.to_string();
            p.photometric.hdr_merge_using = Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr);
            let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
            assert!(
                !r.issues
                    .iter()
                    .any(|i| i.id == "hdr_merge_true_hdr_requires_float_output"),
                "{fmt} must be accepted for true_hdr"
            );
        }
    }

    #[test]
    fn preflight_hdr_float_output_colorspace_info() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.output.format = "exr".to_string();
        p.output.hdr_profile = Some("srgb".to_string());
        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(
            r.issues
                .iter()
                .any(|i| i.id == "hdr_output_profile_coerced"),
            "expected hdr_output_profile_coerced info"
        );
    }

    #[test]
    fn preflight_tiff16f_is_treated_as_hdr_output() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.photometric.hdr_workflow = aurastitch_core::hdr::HdrWorkflow::MergeToHdr;
        p.output.format = "tiff16f".to_string();
        p.output.hdr_profile = Some("srgb".to_string());

        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(
            !r.issues.iter().any(|i| i.id == "hdr_merge_outputs_sdr"),
            "tiff16f should be recognized as HDR"
        );
        assert!(
            r.issues
                .iter()
                .any(|i| i.id == "hdr_output_profile_coerced"),
            "expected profile coercion guidance for tiff16f"
        );
        let (w, h) = p.editor.output_size();
        assert_eq!(
            estimate_output_bytes(&p),
            (w as u64).saturating_mul(h as u64).saturating_mul(6)
        );
    }

    #[test]
    fn preflight_stereo_invalid_without_rig_is_error() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), "a.png");
        touch(tmp.path(), "b.png");

        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.stereo = Some(aurastitch_project::StereoSettingsV1 {
            enabled: true,
            ..Default::default()
        });
        p.rig = None;

        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(r.has_errors());
        assert!(r.issues.iter().any(|i| i.id == "stereo_invalid"));
    }

    #[test]
    fn preflight_stereo_baseline_large_warns() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), "a.png");
        touch(tmp.path(), "b.png");

        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.rig = Some(stereo_rig_two_slots_one_instance());
        p.stereo = Some(aurastitch_project::StereoSettingsV1 {
            enabled: true,
            baseline_m: 0.12,
            ..Default::default()
        });

        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(!r.issues.iter().any(|i| i.id == "stereo_invalid"));
        assert!(r.issues.iter().any(|i| i.id == "stereo_baseline_large"));
    }

    #[test]
    fn preflight_stereo_disparity_large_warns_at_large_width() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), "a.png");
        touch(tmp.path(), "b.png");

        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.editor.output_width = 16000;
        p.editor.output_height = 8000;
        p.rig = Some(stereo_rig_two_slots_one_instance());
        p.stereo = Some(aurastitch_project::StereoSettingsV1 {
            enabled: true,
            baseline_m: 0.089,
            ..Default::default()
        });

        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(r.issues.iter().any(|i| i.id == "stereo_disparity_large"));
        assert!(!r.issues.iter().any(|i| i.id == "stereo_baseline_large"));
    }

    #[test]
    fn preflight_stereo_toe_in_distance_reduces_disparity_warning() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), "a.png");
        touch(tmp.path(), "b.png");

        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.editor.output_width = 16000;
        p.editor.output_height = 8000;
        p.rig = Some(stereo_rig_two_slots_one_instance());
        p.stereo = Some(aurastitch_project::StereoSettingsV1 {
            enabled: true,
            baseline_m: 0.2,
            convergence: aurastitch_project::StereoConvergenceV1 {
                mode: "toe_in".to_string(),
                distance_m: Some(50.0),
                yaw_offset_deg: None,
            },
            ..Default::default()
        });

        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        assert!(!r.issues.iter().any(|i| i.id == "stereo_disparity_large"));
    }

    #[test]
    fn preflight_stereo_seams_unlocked_info() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), "a.png");
        touch(tmp.path(), "b.png");

        let proj_path = tmp.path().join("p.json");
        let mut p = project_with_paths(&[("a.png", true), ("b.png", true)]);
        p.rig = Some(stereo_rig_two_slots_one_instance());
        p.stereo = Some(aurastitch_project::StereoSettingsV1 {
            enabled: true,
            lock_seams_across_eyes: false,
            ..Default::default()
        });

        let r = run_preflight(PreflightOperation::RenderFinal, &proj_path, &p, false);
        let Some(issue) = r.issues.iter().find(|i| i.id == "stereo_seams_unlocked") else {
            panic!("expected stereo_seams_unlocked issue");
        };
        assert_eq!(issue.severity, PreflightSeverity::Info);
    }
}

#[cfg(test)]
mod enabled_semantics_tests {
    use super::*;

    fn make_image(idx: usize, enabled: bool) -> aurastitch_project::ProjectImageV1 {
        aurastitch_project::ProjectImageV1 {
            id: idx as u32,
            image: aurastitch_project::ImageRef {
                path: format!("x{idx}.png").into(),
                content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            exif: None,
            source_metadata: None,
            camera_metadata_override: None,
            lens_group_id: None,
            exposure_group_id: None,
            wb_group_id: None,
            wb_kelvin_offset: 0,
            wb_tint_offset: 0.0,
            enabled,
            viewpoint_correction: false,
            priority: 0,
            blend_priority: 100,
            exposure_gain_rgb: None,
            bracket_id: None,
            exposure_value: None,
            embedded_lens_profile: None,
            unplaced: None,
        }
    }

    /// Preflight counts *enabled* images for the "not_enough_inputs" check.
    ///
    /// Semantics (locked in by this test): the per-image `enabled` flag is the
    /// caller's/UI's responsibility to filter before invoking the pipeline
    /// (see the Tauri `project_enabled_only` remap); preflight reports the
    /// user-visible enabled-input count.
    #[test]
    fn not_enough_inputs_counts_enabled_images_only() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = dir.path().join("p.json");
        for idx in 0..3 {
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                8,
                8,
                image::Rgba([255, 255, 255, 255]),
            ))
            .save(dir.path().join(format!("x{idx}.png")))
            .unwrap();
        }
        let mut project = aurastitch_project::AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![
                make_image(0, true),
                make_image(1, true),
                make_image(2, true),
            ],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: std::collections::BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: std::collections::BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: std::collections::BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: aurastitch_project::PhotometricSettingsV1::default(),
            output: aurastitch_project::OutputSettingsV1::default(),
            color_management: aurastitch_project::ColorManagementSettingsV1::default(),
            metadata: aurastitch_project::ProjectMetadataV1::default(),
            metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: aurastitch_project::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };

        // All enabled: no not_enough_inputs issue.
        let report = run_preflight(
            PreflightOperation::RenderPreview,
            &project_path,
            &project,
            false,
        );
        assert!(!report.issues.iter().any(|i| i.id == "not_enough_inputs"));

        // Disable two of three: user-visible enabled count is 1 → issue.
        project.images[0].enabled = false;
        project.images[1].enabled = false;
        let report = run_preflight(
            PreflightOperation::RenderPreview,
            &project_path,
            &project,
            false,
        );
        let issue = report
            .issues
            .iter()
            .find(|i| i.id == "not_enough_inputs")
            .expect("expected not_enough_inputs with only one enabled image");
        assert_eq!(issue.severity, PreflightSeverity::Error);
    }
}
