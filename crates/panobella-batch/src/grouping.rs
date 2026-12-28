use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use chrono::{Local, LocalResult, TimeZone as _};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GroupingConfigV1 {
    pub version: u32, // = 1

    /// Grouping mode.
    ///
    /// - exif_time: single-camera panorama grouping by capture time + camera/lens identity
    /// - multi_camera_subdir: one subfolder per camera slot; match exposures by time with drift
    /// - multi_camera_filename_prefix: infer camera slot from filename prefix; match by time
    /// - fixed_count: every N images in stable filename order form one project
    /// - content: content-based detection ("detect panoramas by
    ///   content"): group consecutive captures by EXIF-time cadence, splitting
    ///   when the inter-shot gap exceeds `content_gap_multiple ×` the median
    ///   interval
    pub mode: String,

    /// Maximum allowed time gap (seconds) between consecutive images within a panorama group.
    pub pano_gap_seconds: u32,

    /// Clock drift tolerance (seconds) when matching multi-camera slots to the anchor slot.
    pub clock_drift_seconds: u32,

    /// Minimum images required to emit a panorama group.
    pub min_images: u32,

    /// Optional explicit anchor slot for multi-camera modes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_slot: Option<String>,

    /// Filename delimiters for multi_camera_filename_prefix.
    /// The slot is the stem prefix up to the first delimiter match.
    pub filename_prefix_delimiters: String,

    /// If set, apply a fixed bracket size override (N>=2) within each panorama group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bracket_size_override: Option<u32>,

    /// Maximum time span (seconds) for images to be considered part of the same bracket burst.
    pub bracket_span_seconds: u32,

    /// How to interpret capture timestamps that do not include an explicit timezone offset.
    ///
    /// Supported values:
    /// - utc: treat naive timestamps as UTC.
    /// - local: treat naive timestamps as system local time.
    #[serde(default = "default_naive_time_zone")]
    pub naive_time_zone: String,

    /// Fixed-count grouping: images per project (N >= 1).
    ///
    /// Only used by the fixed_count mode. Images are ordered by relative path
    /// (stable filename order) and chunked into consecutive groups of N; the
    /// last group may be short. A short remainder group is kept when it has at
    /// least `min_images` images, otherwise its images are reported unassigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_count_size: Option<u32>,

    /// Content-based detection (`content` mode): the split threshold as a
    /// multiple of the median inter-shot capture interval. A time gap between
    /// two consecutive shots (within one camera identity) splits the panorama
    /// when it is strictly greater than `content_gap_multiple × median`.
    /// Default 3: an in-panorama bracket cadence rarely slows by 3x, while a
    /// break between panoramas usually does. Must be >= 1. The field is
    /// omitted from serialized manifests at the default, so manifests written
    /// before the field existed keep parsing.
    #[serde(
        default = "default_content_gap_multiple",
        skip_serializing_if = "content_gap_multiple_is_default"
    )]
    pub content_gap_multiple: u32,
}

/// Default `content_gap_multiple` (documented on the field).
pub const DEFAULT_CONTENT_GAP_MULTIPLE: u32 = 3;

pub fn default_content_gap_multiple() -> u32 {
    DEFAULT_CONTENT_GAP_MULTIPLE
}

fn content_gap_multiple_is_default(v: &u32) -> bool {
    *v == DEFAULT_CONTENT_GAP_MULTIPLE
}

fn default_naive_time_zone() -> String {
    "utc".to_string()
}

impl Default for GroupingConfigV1 {
    fn default() -> Self {
        Self {
            version: 1,
            mode: "exif_time".to_string(),
            pano_gap_seconds: 30,
            clock_drift_seconds: 2,
            min_images: 2,
            anchor_slot: None,
            filename_prefix_delimiters: "_-".to_string(),
            bracket_size_override: None,
            bracket_span_seconds: 5,
            naive_time_zone: default_naive_time_zone(),
            fixed_count_size: None,
            content_gap_multiple: default_content_gap_multiple(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GroupingManifestV1 {
    pub version: u32, // = 1
    pub config: GroupingConfigV1,
    pub groups: Vec<GroupingManifestGroupV1>,
    #[serde(default)]
    pub unassigned: Vec<GroupingUnassignedImageV1>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GroupingManifestGroupV1 {
    pub id: String,
    /// Optional name hint (not part of identity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Stable capture time hint for the group (best-effort, RFC3339 or normalized).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_time: Option<String>,
    /// Slot -> ordered image list (relative paths).
    ///
    /// For single-camera grouping, this is usually a single slot named "cam0".
    pub slots: BTreeMap<String, Vec<String>>,
    /// Optional bracket sets within this group.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub brackets: Vec<GroupingManifestBracketV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GroupingManifestBracketV1 {
    pub id: String,
    pub images: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GroupingUnassignedImageV1 {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobPlanV1 {
    pub group_id: String,
    pub name_hint: String,
    pub inputs_abs: Vec<PathBuf>,
    pub bracket_ids_by_rel: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupingDiagnosticsV1 {
    pub version: u32, // = 1
    #[serde(default)]
    pub events: Vec<GroupingDiagnosticEventV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupingDiagnosticEventV1 {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupingPlanV1 {
    pub manifest: GroupingManifestV1,
    pub jobs: Vec<JobPlanV1>,
    pub diagnostics: GroupingDiagnosticsV1,
}

#[derive(Debug, Clone)]
pub struct ImageRecordInputV1 {
    pub abs_path: PathBuf,
    pub rel_path: String,
    pub capture_time: Option<String>,
    pub camera_key: String,
    pub lens_key: String,
    pub slot: Option<String>,
    pub exposure_value: Option<f32>,
}

fn normalize_rel_path_for_manifest(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn sha256_hex(s: &str) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

/// Parse a capture time to a Unix timestamp, returning a warning when the
/// naive-time resolution is ambiguous: DST-ambiguous timestamps silently pick
/// the first occurrence, and spring-forward gaps silently fall back to a UTC
/// interpretation. Both mix instants within one shoot if left unreported.
fn parse_capture_time_seconds_with_warning(
    cfg: &GroupingConfigV1,
    s: &str,
) -> (Option<i64>, Option<String>) {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return (None, None);
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        return (Some(dt.timestamp()), None);
    }

    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y:%m:%d %H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(ndt) = chrono::NaiveDateTime::parse_from_str(trimmed, fmt) {
            return match cfg.naive_time_zone.trim().to_ascii_lowercase().as_str() {
                "local" | "system_local" | "localtime" => match Local.from_local_datetime(&ndt) {
                    LocalResult::Single(dt) => (Some(dt.timestamp()), None),
                    LocalResult::Ambiguous(dt, _later) => (
                        Some(dt.timestamp()),
                        Some(format!(
                            "capture time '{trimmed}' is DST-ambiguous in zone '{}';                              using the earlier occurrence",
                            cfg.naive_time_zone
                        )),
                    ),
                    LocalResult::None => (
                        Some(chrono::Utc.from_utc_datetime(&ndt).timestamp()),
                        Some(format!(
                            "capture time '{trimmed}' falls in a DST gap in zone '{}';                              interpreting as UTC",
                            cfg.naive_time_zone
                        )),
                    ),
                },
                _ => (Some(chrono::Utc.from_utc_datetime(&ndt).timestamp()), None),
            };
        }
    }
    (None, None)
}

/// Push a diagnostic event for a capture-time resolution warning.
fn record_time_warning(
    diagnostics: &mut GroupingDiagnosticsV1,
    rel_path: &str,
    warning: Option<String>,
) {
    if let Some(message) = warning {
        diagnostics.events.push(GroupingDiagnosticEventV1 {
            kind: "capture_time_ambiguity".to_string(),
            group_id: None,
            image: Some(rel_path.to_string()),
            slot: None,
            message,
        });
    }
}

fn validate_manifest_relative_path(input_root: &Path, rel: &str) -> anyhow::Result<PathBuf> {
    use std::path::Component;

    let trimmed = rel.trim();
    anyhow::ensure!(
        !trimmed.is_empty(),
        "manifest contains an empty relative path"
    );
    let rel_path = Path::new(trimmed);
    anyhow::ensure!(
        !rel_path.is_absolute(),
        "manifest path must be relative to input_dir: {trimmed}"
    );
    for comp in rel_path.components() {
        match comp {
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                anyhow::bail!("manifest path must stay inside input_dir: {trimmed}");
            }
            Component::Normal(_) => {}
        }
    }
    let joined = input_root.join(rel_path);
    anyhow::ensure!(
        joined.is_file(),
        "manifest input does not exist under input_dir: {trimmed}"
    );
    Ok(joined)
}

pub fn diagnostics_from_manifest_v1(manifest: &GroupingManifestV1) -> GroupingDiagnosticsV1 {
    let mut events: Vec<GroupingDiagnosticEventV1> = Vec::new();
    for group in &manifest.groups {
        for (slot, images) in &group.slots {
            for image in images {
                events.push(GroupingDiagnosticEventV1 {
                    kind: "manifest_assignment".to_string(),
                    group_id: Some(group.id.clone()),
                    image: Some(image.clone()),
                    slot: Some(slot.clone()),
                    message: format!("manifest imports image into slot '{slot}'"),
                });
            }
        }
        for bracket in &group.brackets {
            for image in &bracket.images {
                events.push(GroupingDiagnosticEventV1 {
                    kind: "manifest_bracket".to_string(),
                    group_id: Some(group.id.clone()),
                    image: Some(image.clone()),
                    slot: None,
                    message: format!("manifest keeps bracket '{}'", bracket.id),
                });
            }
        }
    }
    for unassigned in &manifest.unassigned {
        events.push(GroupingDiagnosticEventV1 {
            kind: "manifest_unassigned".to_string(),
            group_id: None,
            image: Some(unassigned.path.clone()),
            slot: None,
            message: format!("manifest leaves image unassigned: {}", unassigned.reason),
        });
    }
    for warning in &manifest.warnings {
        events.push(GroupingDiagnosticEventV1 {
            kind: "manifest_warning".to_string(),
            group_id: None,
            image: None,
            slot: None,
            message: warning.clone(),
        });
    }
    GroupingDiagnosticsV1 { version: 1, events }
}

fn derive_slot_from_filename_prefix(cfg: &GroupingConfigV1, rel_path: &str) -> Option<String> {
    let fname = std::path::Path::new(rel_path)
        .file_name()
        .and_then(|s| s.to_str())?;
    let stem = std::path::Path::new(fname)
        .file_stem()
        .and_then(|s| s.to_str())?;
    if stem.trim().is_empty() {
        return None;
    }
    let delims = cfg.filename_prefix_delimiters.as_str();
    let mut cut = stem.len();
    for (i, ch) in stem.char_indices() {
        if delims.contains(ch) {
            cut = i;
            break;
        }
    }
    let prefix = stem[..cut].trim();
    if prefix.is_empty() {
        None
    } else {
        Some(prefix.to_string())
    }
}

fn derive_slot_from_subdir(rel_path: &str) -> Option<String> {
    let norm = rel_path.replace('\\', "/");
    let first = norm.split('/').next().unwrap_or("");
    let first = first.trim();
    if first.is_empty() {
        None
    } else {
        Some(first.to_string())
    }
}

fn stable_group_id(members_rel: &[String]) -> String {
    let mut v: Vec<String> = members_rel.to_vec();
    v.sort();
    v.dedup();
    // kept: part of stored fingerprints (the old name is part of the value).
    sha256_hex(&format!("aurastitch:grouping:v1:{}", v.join("\n")))
}

fn stable_bracket_id(members_rel: &[String]) -> String {
    let mut v: Vec<String> = members_rel.to_vec();
    v.sort();
    v.dedup();
    // kept: part of stored fingerprints (the old name is part of the value).
    sha256_hex(&format!("aurastitch:grouping_bracket:v1:{}", v.join("\n")))
}

fn default_single_slot_name() -> String {
    "cam0".to_string()
}

fn sanitize_name_hint(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        let ok = ch.is_ascii_alphanumeric() || ch == '-' || ch == '_';
        out.push(if ok { ch } else { '_' });
    }
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "job".to_string()
    } else {
        trimmed.to_string()
    }
}

fn group_exif_time(
    cfg: &GroupingConfigV1,
    mut inputs: Vec<ImageRecordInputV1>,
    diagnostics: &mut GroupingDiagnosticsV1,
) -> (
    Vec<GroupingManifestGroupV1>,
    Vec<GroupingUnassignedImageV1>,
    Vec<JobPlanV1>,
) {
    // Drop missing times (explainable).
    let mut with_time: Vec<(i64, ImageRecordInputV1)> = Vec::new();
    let mut unassigned: Vec<GroupingUnassignedImageV1> = Vec::new();
    for r in inputs.drain(..) {
        let (ts, warn) = r
            .capture_time
            .as_deref()
            .map(|s| parse_capture_time_seconds_with_warning(cfg, s))
            .unwrap_or((None, None));
        let Some(ts) = ts else {
            unassigned.push(GroupingUnassignedImageV1 {
                path: r.rel_path.clone(),
                reason: "missing_or_unparseable_capture_time".to_string(),
            });
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "unassigned".to_string(),
                group_id: None,
                image: Some(r.rel_path.clone()),
                slot: None,
                message: "missing or unparseable capture_time".to_string(),
            });
            continue;
        };
        record_time_warning(diagnostics, &r.rel_path, warn);
        with_time.push((ts, r));
    }

    // Partition by camera/lens identity for safety.
    let mut by_identity: BTreeMap<(String, String), Vec<(i64, ImageRecordInputV1)>> =
        BTreeMap::new();
    for (ts, r) in with_time {
        by_identity
            .entry((r.camera_key.clone(), r.lens_key.clone()))
            .or_default()
            .push((ts, r));
    }

    let mut groups_out: Vec<GroupingManifestGroupV1> = Vec::new();
    let mut jobs: Vec<JobPlanV1> = Vec::new();

    for ((_cam, _lens), mut items) in by_identity {
        items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.rel_path.cmp(&b.1.rel_path)));

        let gap = cfg.pano_gap_seconds as i64;
        let mut start = 0usize;
        while start < items.len() {
            let mut end = start + 1;
            while end < items.len() {
                let dt = items[end].0.saturating_sub(items[end - 1].0).abs();
                if dt > gap {
                    diagnostics.events.push(GroupingDiagnosticEventV1 {
                        kind: "split".to_string(),
                        group_id: None,
                        image: Some(items[end].1.rel_path.clone()),
                        slot: None,
                        message: format!("time gap {dt}s > {gap}s"),
                    });
                    break;
                }
                end += 1;
            }

            let slice = &items[start..end];
            if slice.len() < cfg.min_images as usize {
                for (_ts, r) in slice {
                    unassigned.push(GroupingUnassignedImageV1 {
                        path: r.rel_path.clone(),
                        reason: "group_too_small".to_string(),
                    });
                    diagnostics.events.push(GroupingDiagnosticEventV1 {
                        kind: "unassigned".to_string(),
                        group_id: None,
                        image: Some(r.rel_path.clone()),
                        slot: Some(default_single_slot_name()),
                        message: format!(
                            "candidate EXIF-time group had {} images < min_images {}",
                            slice.len(),
                            cfg.min_images
                        ),
                    });
                }
                start = end;
                continue;
            }

            let slot = default_single_slot_name();
            let mut rels: Vec<String> = slice.iter().map(|(_ts, r)| r.rel_path.clone()).collect();
            rels.sort();
            rels.dedup();
            let gid = stable_group_id(&rels);

            // Group total span: one inter-shot gap below pano_gap_seconds
            // chains an arbitrarily long shoot into a single group, so flag
            // groups whose span is implausible relative to the configured gap.
            {
                let span_limit = (cfg.pano_gap_seconds as i64 * 10).max(60);
                let span = slice.last().map(|(ts, _)| *ts).unwrap_or(0)
                    - slice.first().map(|(ts, _)| *ts).unwrap_or(0);
                if span > span_limit {
                    let msg = format!(
                        "group {gid} spans {span}s, more than 10x pano_gap_seconds ({}s); check the gap configuration or capture times",
                        cfg.pano_gap_seconds
                    );
                    diagnostics.events.push(GroupingDiagnosticEventV1 {
                        kind: "group_span_warning".to_string(),
                        group_id: Some(gid.clone()),
                        image: None,
                        slot: None,
                        message: msg,
                    });
                }
            }

            let capture_time_hint = slice.first().and_then(|(_ts, r)| r.capture_time.clone());

            let mut slots: BTreeMap<String, Vec<String>> = BTreeMap::new();
            // Keep a stable, capture-order list for the slot.
            slots.insert(
                slot.clone(),
                slice.iter().map(|(_ts, r)| r.rel_path.clone()).collect(),
            );

            let mut bracket_ids_by_rel: BTreeMap<String, String> = BTreeMap::new();
            let mut brackets: Vec<GroupingManifestBracketV1> = Vec::new();
            if let Some(n) = cfg.bracket_size_override {
                if n >= 2 {
                    let ordered: Vec<ImageRecordInputV1> =
                        slice.iter().map(|x| x.1.clone()).collect();
                    let (brs, ids) = build_brackets_for_group(cfg, &ordered, diagnostics, &gid);
                    brackets = brs;
                    bracket_ids_by_rel = ids;
                }
            }

            let name_hint = sanitize_name_hint(
                slice
                    .first()
                    .map(|(_ts, r)| r.rel_path.as_str())
                    .unwrap_or("job"),
            );

            groups_out.push(GroupingManifestGroupV1 {
                id: gid.clone(),
                name: Some(name_hint.clone()),
                capture_time: capture_time_hint,
                slots,
                brackets,
            });

            for (_ts, r) in slice {
                diagnostics.events.push(GroupingDiagnosticEventV1 {
                    kind: "assigned".to_string(),
                    group_id: Some(gid.clone()),
                    image: Some(r.rel_path.clone()),
                    slot: Some(slot.clone()),
                    message: format!(
                        "assigned by EXIF-time grouping within {}s gap for camera '{}' lens '{}'",
                        cfg.pano_gap_seconds, r.camera_key, r.lens_key
                    ),
                });
            }

            let mut inputs_abs: Vec<PathBuf> = Vec::new();
            for (_ts, r) in slice {
                inputs_abs.push(r.abs_path.clone());
            }
            jobs.push(JobPlanV1 {
                group_id: gid,
                name_hint,
                inputs_abs,
                bracket_ids_by_rel,
            });

            start = end;
        }
    }

    // Stable order across identity partitions.
    groups_out.sort_by(|a, b| {
        a.capture_time
            .as_deref()
            .unwrap_or("")
            .cmp(b.capture_time.as_deref().unwrap_or(""))
            .then_with(|| a.id.cmp(&b.id))
    });
    jobs.sort_by(|a, b| {
        a.name_hint
            .cmp(&b.name_hint)
            .then_with(|| a.group_id.cmp(&b.group_id))
    });

    (groups_out, unassigned, jobs)
}

fn group_fixed_count(
    cfg: &GroupingConfigV1,
    inputs: Vec<ImageRecordInputV1>,
    diagnostics: &mut GroupingDiagnosticsV1,
) -> (
    Vec<GroupingManifestGroupV1>,
    Vec<GroupingUnassignedImageV1>,
    Vec<JobPlanV1>,
) {
    let n = match cfg.fixed_count_size {
        Some(n) if n >= 1 => n as usize,
        other => {
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "error".to_string(),
                group_id: None,
                image: None,
                slot: None,
                message: format!(
                    "fixed_count grouping requires fixed_count_size >= 1 (got {other:?})"
                ),
            });
            return (Vec::new(), Vec::new(), Vec::new());
        }
    };

    // Stable filename order: sort by relative path. Records arrive sorted by
    // absolute path from collect_image_records_from_paths_v1, but the relative
    // path is the manifest-facing identity, so order on it directly.
    let mut items = inputs;
    items.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));

    let min_last = cfg.min_images.max(1) as usize;
    let mut groups_out: Vec<GroupingManifestGroupV1> = Vec::new();
    let mut unassigned: Vec<GroupingUnassignedImageV1> = Vec::new();
    let mut jobs: Vec<JobPlanV1> = Vec::new();

    for chunk in items.chunks(n) {
        let rels: Vec<String> = chunk.iter().map(|r| r.rel_path.clone()).collect();
        let is_remainder = chunk.len() < n;

        if is_remainder && chunk.len() < min_last {
            // Remainder policy: the last group may be short, but a remainder
            // below min_images is rejected and reported unassigned.
            for r in chunk {
                unassigned.push(GroupingUnassignedImageV1 {
                    path: r.rel_path.clone(),
                    reason: "remainder_too_small".to_string(),
                });
                diagnostics.events.push(GroupingDiagnosticEventV1 {
                    kind: "unassigned".to_string(),
                    group_id: None,
                    image: Some(r.rel_path.clone()),
                    slot: Some(default_single_slot_name()),
                    message: format!(
                        "fixed-count remainder group had {} images < min_images {}",
                        chunk.len(),
                        cfg.min_images
                    ),
                });
            }
            continue;
        }

        let mut sorted: Vec<String> = rels.clone();
        sorted.sort();
        sorted.dedup();
        let gid = stable_group_id(&sorted);

        let slot = default_single_slot_name();
        let mut slots: BTreeMap<String, Vec<String>> = BTreeMap::new();
        slots.insert(slot.clone(), rels.clone());

        let name_hint =
            sanitize_name_hint(chunk.first().map(|r| r.rel_path.as_str()).unwrap_or("job"));
        let capture_time_hint = chunk.first().and_then(|r| r.capture_time.clone());

        groups_out.push(GroupingManifestGroupV1 {
            id: gid.clone(),
            name: Some(name_hint.clone()),
            capture_time: capture_time_hint,
            slots,
            brackets: Vec::new(),
        });

        for r in chunk {
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "assigned".to_string(),
                group_id: Some(gid.clone()),
                image: Some(r.rel_path.clone()),
                slot: Some(slot.clone()),
                message: format!("assigned by fixed-count grouping (N={n})"),
            });
        }

        jobs.push(JobPlanV1 {
            group_id: gid,
            name_hint,
            inputs_abs: chunk.iter().map(|r| r.abs_path.clone()).collect(),
            bracket_ids_by_rel: BTreeMap::new(),
        });
    }

    // Stable output ordering, matching the other modes.
    groups_out.sort_by(|a, b| {
        a.capture_time
            .as_deref()
            .unwrap_or("")
            .cmp(b.capture_time.as_deref().unwrap_or(""))
            .then_with(|| a.id.cmp(&b.id))
    });
    jobs.sort_by(|a, b| {
        a.name_hint
            .cmp(&b.name_hint)
            .then_with(|| a.group_id.cmp(&b.group_id))
    });

    (groups_out, unassigned, jobs)
}

/// Median of a list of inter-shot intervals in seconds. Deterministic: the
/// list is sorted numerically; an even count averages the two middle values.
/// An empty list (fewer than 2 timed images) yields 0.0.
fn median_interval_seconds(mut gaps: Vec<i64>) -> f64 {
    if gaps.is_empty() {
        return 0.0;
    }
    gaps.sort_unstable();
    let n = gaps.len();
    if n % 2 == 1 {
        gaps[n / 2] as f64
    } else {
        (gaps[n / 2 - 1] + gaps[n / 2]) as f64 / 2.0
    }
}

/// Content-based panorama detection ("detect panoramas by
/// content"): images are ordered by capture time (ties broken by relative
/// path — deterministic) within one camera/lens identity, and the run is cut
/// into panoramas wherever the inter-shot gap strictly exceeds
/// `content_gap_multiple × median_interval`.
///
/// Signal + threshold (documented contract):
/// - signal: EXIF capture timestamps (already surfaced by the metadata
///   summarize pass); images without a usable timestamp are reported
///   unassigned (`missing_or_unparseable_capture_time`), matching exif_time.
/// - median: over ALL inter-shot gaps of the identity partition (all shots,
///   not per candidate panorama), so the threshold is data-driven and stable.
/// - split rule: `gap > content_gap_multiple × median` (strictly greater — a
///   gap exactly at the threshold keeps the run together).
/// - degenerate median (0 s: identical timestamps or a single gap): falls
///   back to the absolute `pano_gap_seconds` threshold, since a multiple of
///   zero carries no information.
/// - with only two timed images the single gap IS the median, so no multiple
///   >= 1 can split them; that ambiguity is inherent to the semantics.
fn group_content_time(
    cfg: &GroupingConfigV1,
    mut inputs: Vec<ImageRecordInputV1>,
    diagnostics: &mut GroupingDiagnosticsV1,
) -> (
    Vec<GroupingManifestGroupV1>,
    Vec<GroupingUnassignedImageV1>,
    Vec<JobPlanV1>,
) {
    if cfg.content_gap_multiple < 1 {
        diagnostics.events.push(GroupingDiagnosticEventV1 {
            kind: "error".to_string(),
            group_id: None,
            image: None,
            slot: None,
            message: format!(
                "content grouping requires content_gap_multiple >= 1 (got {})",
                cfg.content_gap_multiple
            ),
        });
        return (Vec::new(), Vec::new(), Vec::new());
    }

    // Drop missing times (explainable), same as exif_time.
    let mut with_time: Vec<(i64, ImageRecordInputV1)> = Vec::new();
    let mut unassigned: Vec<GroupingUnassignedImageV1> = Vec::new();
    for r in inputs.drain(..) {
        let (ts, warn) = r
            .capture_time
            .as_deref()
            .map(|s| parse_capture_time_seconds_with_warning(cfg, s))
            .unwrap_or((None, None));
        let Some(ts) = ts else {
            unassigned.push(GroupingUnassignedImageV1 {
                path: r.rel_path.clone(),
                reason: "missing_or_unparseable_capture_time".to_string(),
            });
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "unassigned".to_string(),
                group_id: None,
                image: Some(r.rel_path.clone()),
                slot: None,
                message: "missing or unparseable capture_time".to_string(),
            });
            continue;
        };
        record_time_warning(diagnostics, &r.rel_path, warn);
        with_time.push((ts, r));
    }

    // Partition by camera/lens identity for safety: a two-body shoot would
    // otherwise interleave timelines and corrupt the interval statistics.
    let mut by_identity: BTreeMap<(String, String), Vec<(i64, ImageRecordInputV1)>> =
        BTreeMap::new();
    for (ts, r) in with_time {
        by_identity
            .entry((r.camera_key.clone(), r.lens_key.clone()))
            .or_default()
            .push((ts, r));
    }

    let mut groups_out: Vec<GroupingManifestGroupV1> = Vec::new();
    let mut jobs: Vec<JobPlanV1> = Vec::new();

    for ((_cam, _lens), mut items) in by_identity {
        // Deterministic order: capture time, ties by relative path.
        items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.rel_path.cmp(&b.1.rel_path)));

        let gaps: Vec<i64> = items
            .windows(2)
            .map(|w| w[1].0.saturating_sub(w[0].0))
            .collect();
        let median = median_interval_seconds(gaps);
        let (threshold, threshold_label) = if median > 0.0 {
            (
                cfg.content_gap_multiple as f64 * median,
                format!("{}x median interval {median:.3}s", cfg.content_gap_multiple),
            )
        } else {
            // Degenerate median: identical timestamps (or one gap of zero).
            // Fall back to the absolute gap so zero-multiple math cannot
            // silently merge an entire card into one panorama.
            (
                cfg.pano_gap_seconds as f64,
                format!(
                    "absolute pano_gap_seconds {}s (median interval is 0)",
                    cfg.pano_gap_seconds
                ),
            )
        };

        let mut start = 0usize;
        while start < items.len() {
            let mut end = start + 1;
            while end < items.len() {
                let dt = items[end].0.saturating_sub(items[end - 1].0);
                if dt as f64 > threshold {
                    diagnostics.events.push(GroupingDiagnosticEventV1 {
                        kind: "split".to_string(),
                        group_id: None,
                        image: Some(items[end].1.rel_path.clone()),
                        slot: None,
                        message: format!("time gap {dt}s > {threshold_label}"),
                    });
                    break;
                }
                end += 1;
            }

            let slice = &items[start..end];
            if slice.len() < cfg.min_images as usize {
                for (_ts, r) in slice {
                    unassigned.push(GroupingUnassignedImageV1 {
                        path: r.rel_path.clone(),
                        reason: "group_too_small".to_string(),
                    });
                    diagnostics.events.push(GroupingDiagnosticEventV1 {
                        kind: "unassigned".to_string(),
                        group_id: None,
                        image: Some(r.rel_path.clone()),
                        slot: Some(default_single_slot_name()),
                        message: format!(
                            "candidate content-detected group had {} images < min_images {}",
                            slice.len(),
                            cfg.min_images
                        ),
                    });
                }
                start = end;
                continue;
            }

            let slot = default_single_slot_name();
            let mut rels: Vec<String> = slice.iter().map(|(_ts, r)| r.rel_path.clone()).collect();
            rels.sort();
            rels.dedup();
            let gid = stable_group_id(&rels);

            let capture_time_hint = slice.first().and_then(|(_ts, r)| r.capture_time.clone());

            let mut slots: BTreeMap<String, Vec<String>> = BTreeMap::new();
            slots.insert(
                slot.clone(),
                slice.iter().map(|(_ts, r)| r.rel_path.clone()).collect(),
            );

            let mut bracket_ids_by_rel: BTreeMap<String, String> = BTreeMap::new();
            let mut brackets: Vec<GroupingManifestBracketV1> = Vec::new();
            if let Some(n) = cfg.bracket_size_override {
                if n >= 2 {
                    let ordered: Vec<ImageRecordInputV1> =
                        slice.iter().map(|x| x.1.clone()).collect();
                    let (brs, ids) = build_brackets_for_group(cfg, &ordered, diagnostics, &gid);
                    brackets = brs;
                    bracket_ids_by_rel = ids;
                }
            }

            let name_hint = sanitize_name_hint(
                slice
                    .first()
                    .map(|(_ts, r)| r.rel_path.as_str())
                    .unwrap_or("job"),
            );

            groups_out.push(GroupingManifestGroupV1 {
                id: gid.clone(),
                name: Some(name_hint.clone()),
                capture_time: capture_time_hint,
                slots,
                brackets,
            });

            for (_ts, r) in slice {
                diagnostics.events.push(GroupingDiagnosticEventV1 {
                    kind: "assigned".to_string(),
                    group_id: Some(gid.clone()),
                    image: Some(r.rel_path.clone()),
                    slot: Some(slot.clone()),
                    message: format!("assigned by content detection (split at {threshold_label})"),
                });
            }

            let inputs_abs: Vec<PathBuf> =
                slice.iter().map(|(_ts, r)| r.abs_path.clone()).collect();
            jobs.push(JobPlanV1 {
                group_id: gid,
                name_hint,
                inputs_abs,
                bracket_ids_by_rel,
            });

            start = end;
        }
    }

    // Stable order across identity partitions (matches the other modes).
    groups_out.sort_by(|a, b| {
        a.capture_time
            .as_deref()
            .unwrap_or("")
            .cmp(b.capture_time.as_deref().unwrap_or(""))
            .then_with(|| a.id.cmp(&b.id))
    });
    jobs.sort_by(|a, b| {
        a.name_hint
            .cmp(&b.name_hint)
            .then_with(|| a.group_id.cmp(&b.group_id))
    });

    (groups_out, unassigned, jobs)
}

fn build_brackets_for_group(
    cfg: &GroupingConfigV1,
    ordered_images: &[ImageRecordInputV1],
    diagnostics: &mut GroupingDiagnosticsV1,
    group_id: &str,
) -> (Vec<GroupingManifestBracketV1>, BTreeMap<String, String>) {
    #[derive(Clone)]
    enum BurstAction {
        Leftover(usize),
        Group(usize),
    }

    #[derive(Clone)]
    struct BurstPlan {
        leftovers: usize,
        total_span: i64,
        actions: Vec<BurstAction>,
    }

    fn better_plan(a: &BurstPlan, b: &BurstPlan) -> bool {
        (a.leftovers, a.total_span, a.actions.len()) < (b.leftovers, b.total_span, b.actions.len())
    }

    fn choose_burst_plan(items: &[(i64, String)], n: usize) -> BurstPlan {
        fn solve(
            items: &[(i64, String)],
            n: usize,
            i: usize,
            memo: &mut BTreeMap<usize, BurstPlan>,
        ) -> BurstPlan {
            if let Some(plan) = memo.get(&i) {
                return plan.clone();
            }
            if i >= items.len() {
                let base = BurstPlan {
                    leftovers: 0,
                    total_span: 0,
                    actions: Vec::new(),
                };
                memo.insert(i, base.clone());
                return base;
            }

            let mut best = {
                let mut rest = solve(items, n, i + 1, memo);
                rest.leftovers += 1;
                rest.actions.insert(0, BurstAction::Leftover(i));
                rest
            };

            if i + n <= items.len() {
                let mut rest = solve(items, n, i + n, memo);
                rest.total_span += items[i + n - 1].0.saturating_sub(items[i].0).abs();
                rest.actions.insert(0, BurstAction::Group(i));
                if better_plan(&rest, &best) {
                    best = rest;
                }
            }

            memo.insert(i, best.clone());
            best
        }

        let mut memo = BTreeMap::new();
        solve(items, n, 0, &mut memo)
    }

    let n = cfg.bracket_size_override.unwrap_or(0) as usize;
    let span = cfg.bracket_span_seconds as i64;
    if n < 2 {
        return (Vec::new(), BTreeMap::new());
    }

    // Require capture times for bracket linking.
    let mut items: Vec<(i64, String)> = Vec::new();
    for r in ordered_images {
        let (ts, warn) = r
            .capture_time
            .as_deref()
            .map(|s| parse_capture_time_seconds_with_warning(cfg, s))
            .unwrap_or((None, None));
        let Some(ts) = ts else {
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "bracket_skip".to_string(),
                group_id: Some(group_id.to_string()),
                image: Some(r.rel_path.clone()),
                slot: None,
                message: "missing capture_time; cannot bracket".to_string(),
            });
            continue;
        };
        record_time_warning(diagnostics, &r.rel_path, warn);
        items.push((ts, r.rel_path.clone()));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    // Build bursts by span from the first element.
    let mut brackets: Vec<GroupingManifestBracketV1> = Vec::new();
    let mut bracket_ids_by_rel: BTreeMap<String, String> = BTreeMap::new();
    let mut i = 0usize;
    while i < items.len() {
        let start_ts = items[i].0;
        let mut j = i + 1;
        while j < items.len() {
            let dt = items[j].0.saturating_sub(start_ts).abs();
            if dt > span {
                break;
            }
            j += 1;
        }
        let burst = &items[i..j];
        let plan = choose_burst_plan(burst, n);
        for action in plan.actions {
            match action {
                BurstAction::Group(start) => {
                    let members: Vec<String> = burst[start..start + n]
                        .iter()
                        .map(|x| x.1.clone())
                        .collect();
                    let bid = stable_bracket_id(&members);
                    brackets.push(GroupingManifestBracketV1 {
                        id: bid.clone(),
                        images: members.clone(),
                    });
                    for m in members {
                        bracket_ids_by_rel.insert(m, bid.clone());
                    }
                }
                BurstAction::Leftover(idx) => {
                    let leftover = &burst[idx];
                    let remaining = plan.leftovers.max(1);
                    diagnostics.events.push(GroupingDiagnosticEventV1 {
                        kind: "bracket_incomplete".to_string(),
                        group_id: Some(group_id.to_string()),
                        image: Some(leftover.1.clone()),
                        slot: None,
                        message: format!(
                            "leftover image in imperfect burst while linking bracket size {n} ({} leftover in burst)",
                            remaining
                        ),
                    });
                }
            }
        }
        i = j;
    }

    (brackets, bracket_ids_by_rel)
}

fn group_multi_camera_anchor_match(
    cfg: &GroupingConfigV1,
    mut inputs: Vec<ImageRecordInputV1>,
    slot_mode: &str,
    diagnostics: &mut GroupingDiagnosticsV1,
) -> (
    Vec<GroupingManifestGroupV1>,
    Vec<GroupingUnassignedImageV1>,
    Vec<JobPlanV1>,
    Vec<String>,
) {
    let mut with_time: Vec<(i64, ImageRecordInputV1)> = Vec::new();
    let mut unassigned: Vec<GroupingUnassignedImageV1> = Vec::new();
    for mut r in inputs.drain(..) {
        if r.slot.is_none() {
            r.slot = match slot_mode {
                "subdir" => derive_slot_from_subdir(&r.rel_path),
                "filename_prefix" => derive_slot_from_filename_prefix(cfg, &r.rel_path),
                _ => None,
            };
        }
        let Some(slot) = r.slot.clone() else {
            unassigned.push(GroupingUnassignedImageV1 {
                path: r.rel_path.clone(),
                reason: "missing_slot".to_string(),
            });
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "unassigned".to_string(),
                group_id: None,
                image: Some(r.rel_path.clone()),
                slot: None,
                message: "could not derive slot".to_string(),
            });
            continue;
        };

        let (ts, warn) = r
            .capture_time
            .as_deref()
            .map(|s| parse_capture_time_seconds_with_warning(cfg, s))
            .unwrap_or((None, None));
        let Some(ts) = ts else {
            unassigned.push(GroupingUnassignedImageV1 {
                path: r.rel_path.clone(),
                reason: "missing_or_unparseable_capture_time".to_string(),
            });
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "unassigned".to_string(),
                group_id: None,
                image: Some(r.rel_path.clone()),
                slot: Some(slot),
                message: "missing or unparseable capture_time".to_string(),
            });
            continue;
        };
        record_time_warning(diagnostics, &r.rel_path, warn);
        with_time.push((ts, r));
    }

    // Group by slot.
    let mut by_slot: BTreeMap<String, Vec<(i64, ImageRecordInputV1)>> = BTreeMap::new();
    for (ts, r) in with_time {
        let slot = r.slot.clone().unwrap_or_default();
        by_slot.entry(slot).or_default().push((ts, r));
    }
    for v in by_slot.values_mut() {
        v.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.rel_path.cmp(&b.1.rel_path)));
    }
    let slots_all: Vec<String> = by_slot.keys().cloned().collect();

    if let Some(configured) = cfg.anchor_slot.as_deref() {
        if !by_slot.contains_key(configured) {
            // A configured anchor that matches no observed slot previously fell
            // back to the alphabetically-first slot silently; that is almost
            // always a configuration mistake, so surface it as an error event
            // and refuse to guess.
            let msg = format!(
                "configured anchor_slot '{configured}' matches no observed slot (observed: {})",
                slots_all.join(", ")
            );
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "error".to_string(),
                group_id: None,
                image: None,
                slot: Some(configured.to_string()),
                message: msg,
            });
            return (Vec::new(), unassigned, Vec::new(), slots_all);
        }
    }

    let anchor = cfg
        .anchor_slot
        .clone()
        .or_else(|| slots_all.first().cloned());
    let Some(anchor_slot) = anchor else {
        return (Vec::new(), unassigned, Vec::new(), slots_all);
    };

    let drift = cfg.clock_drift_seconds as i64;
    let anchor_items = by_slot.get(&anchor_slot).cloned().unwrap_or_default();

    // Track used images by rel path.
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut groups_out: Vec<GroupingManifestGroupV1> = Vec::new();
    let mut jobs: Vec<JobPlanV1> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for (k, (ts_anchor, rec_anchor)) in anchor_items.iter().enumerate() {
        if used.contains(&rec_anchor.rel_path) {
            continue;
        }
        let ts_anchor = *ts_anchor;
        // Greedy matching with one-anchor lookahead: an earlier anchor must not
        // steal the only viable match of a later anchor. When the best match is
        // at least as close to the next anchor *and* the next anchor would have
        // no other candidate for the slot, the match is deferred to it. In the
        // equidistant case this deterministically pairs the image with the
        // later anchor.
        let ts_next_anchor = anchor_items
            .get(k + 1)
            .filter(|(_ts, rec)| !used.contains(&rec.rel_path))
            .map(|(ts, _)| *ts);
        let mut slots_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut abs_paths: Vec<PathBuf> = Vec::new();
        let mut group_rels: Vec<String> = Vec::new();
        let mut group_ts: Vec<i64> = Vec::new();
        let mut missing_slots: Vec<String> = Vec::new();

        // Anchor always included.
        used.insert(rec_anchor.rel_path.clone());
        group_rels.push(rec_anchor.rel_path.clone());
        group_ts.push(ts_anchor);
        abs_paths.push(rec_anchor.abs_path.clone());
        slots_map
            .entry(anchor_slot.clone())
            .or_default()
            .push(rec_anchor.rel_path.clone());

        for slot in &slots_all {
            if slot == &anchor_slot {
                continue;
            }
            let Some(items) = by_slot.get(slot) else {
                missing_slots.push(slot.clone());
                continue;
            };
            // Find best unused match within drift. The tuple carries
            // (distance, capture instant, record) so the lookahead below can
            // reason about the match's position in time.
            let mut best: Option<(i64, i64, &ImageRecordInputV1)> = None;
            for (ts, r) in items {
                if used.contains(&r.rel_path) {
                    continue;
                }
                let dt = (*ts).saturating_sub(ts_anchor).abs();
                if dt > drift {
                    continue;
                }
                match &best {
                    None => best = Some((dt, *ts, r)),
                    Some((best_dt, _best_ts, best_r)) => {
                        if dt < *best_dt || (dt == *best_dt && r.rel_path < best_r.rel_path) {
                            best = Some((dt, *ts, r));
                        }
                    }
                }
            }
            let mut deferred = false;
            if let (Some((dt, ts_best, r)), Some(ts_next)) = (best.as_ref(), ts_next_anchor) {
                let dt_next = (ts_best - ts_next).abs();
                if dt_next <= *dt {
                    // Would the next anchor still have a candidate for this
                    // slot if we claim `r` now?
                    let next_has_other = items.iter().any(|(ts, cand)| {
                        cand.rel_path != r.rel_path
                            && !used.contains(&cand.rel_path)
                            && (*ts).saturating_sub(ts_next).abs() <= drift
                    });
                    if !next_has_other {
                        diagnostics.events.push(GroupingDiagnosticEventV1 {
                            kind: "slot_deferred".to_string(),
                            group_id: None,
                            image: Some(r.rel_path.clone()),
                            slot: Some(slot.clone()),
                            message: format!(
                                "deferring slot '{slot}' to the next anchor: it is the only viable match there (dt here {dt}s, dt there {dt_next}s)"
                            ),
                        });
                        deferred = true;
                    }
                }
            }
            if deferred {
                continue;
            }
            if let Some((_dt, ts_matched, r)) = best {
                used.insert(r.rel_path.clone());
                group_rels.push(r.rel_path.clone());
                group_ts.push(ts_matched);
                abs_paths.push(r.abs_path.clone());
                slots_map
                    .entry(slot.clone())
                    .or_default()
                    .push(r.rel_path.clone());
            } else {
                missing_slots.push(slot.clone());
            }
        }

        let gid = stable_group_id(&group_rels);

        if !missing_slots.is_empty() {
            let msg = format!("group {gid} missing slots: {}", missing_slots.join(", "));
            warnings.push(msg.clone());
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "missing_slot".to_string(),
                group_id: Some(gid.clone()),
                image: None,
                slot: None,
                message: msg,
            });
        }

        if group_rels.len() < cfg.min_images as usize {
            for rel in &group_rels {
                unassigned.push(GroupingUnassignedImageV1 {
                    path: rel.clone(),
                    reason: "group_too_small".to_string(),
                });
                diagnostics.events.push(GroupingDiagnosticEventV1 {
                    kind: "unassigned".to_string(),
                    group_id: Some(gid.clone()),
                    image: Some(rel.clone()),
                    slot: None,
                    message: format!(
                        "candidate multi-camera group had {} images < min_images {}",
                        group_rels.len(),
                        cfg.min_images
                    ),
                });
            }
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "group_skipped".to_string(),
                group_id: Some(gid),
                image: None,
                slot: None,
                message: format!(
                    "group had {} images < min_images {}",
                    group_rels.len(),
                    cfg.min_images
                ),
            });
            continue;
        }

        let name_hint =
            sanitize_name_hint(rec_anchor.rel_path.split('/').next_back().unwrap_or("job"));
        // Group total span: one inter-shot gap below pano_gap_seconds merges an
        // arbitrarily long shoot into a single group (documented behavior), so
        // flag groups whose span is implausible relative to the configured gap.
        {
            let span_limit = (cfg.pano_gap_seconds as i64 * 10).max(60);
            if let (Some(min_ts), Some(max_ts)) = (group_ts.iter().min(), group_ts.iter().max()) {
                let span = max_ts.saturating_sub(*min_ts);
                if span > span_limit {
                    let msg = format!(
                        "group {gid} spans {span}s, more than 10x pano_gap_seconds ({}s); check the gap configuration or capture times",
                        cfg.pano_gap_seconds
                    );
                    warnings.push(msg.clone());
                    diagnostics.events.push(GroupingDiagnosticEventV1 {
                        kind: "group_span_warning".to_string(),
                        group_id: Some(gid.clone()),
                        image: None,
                        slot: None,
                        message: msg,
                    });
                }
            }
        }
        groups_out.push(GroupingManifestGroupV1 {
            id: gid.clone(),
            name: Some(name_hint.clone()),
            capture_time: rec_anchor.capture_time.clone(),
            slots: slots_map,
            brackets: Vec::new(),
        });

        for (slot, images) in &groups_out.last().expect("group just pushed").slots {
            for rel in images {
                diagnostics.events.push(GroupingDiagnosticEventV1 {
                    kind: "assigned".to_string(),
                    group_id: Some(gid.clone()),
                    image: Some(rel.clone()),
                    slot: Some(slot.clone()),
                    message: if slot == &anchor_slot {
                        format!("assigned as anchor slot '{slot}'")
                    } else {
                        format!(
                            "assigned to slot '{slot}' within {}s anchor drift tolerance",
                            cfg.clock_drift_seconds
                        )
                    },
                });
            }
        }

        jobs.push(JobPlanV1 {
            group_id: gid,
            name_hint,
            inputs_abs: abs_paths,
            bracket_ids_by_rel: BTreeMap::new(),
        });
    }

    // Unused images become unassigned.
    for (slot, items) in by_slot {
        for (_ts, r) in items {
            if used.contains(&r.rel_path) {
                continue;
            }
            unassigned.push(GroupingUnassignedImageV1 {
                path: r.rel_path.clone(),
                reason: "unmatched_to_anchor".to_string(),
            });
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "unassigned".to_string(),
                group_id: None,
                image: Some(r.rel_path.clone()),
                slot: Some(slot.clone()),
                message: "no anchor match within drift".to_string(),
            });
        }
    }

    // Stable output ordering.
    groups_out.sort_by(|a, b| {
        a.capture_time
            .as_deref()
            .unwrap_or("")
            .cmp(b.capture_time.as_deref().unwrap_or(""))
            .then_with(|| a.id.cmp(&b.id))
    });
    jobs.sort_by(|a, b| {
        a.name_hint
            .cmp(&b.name_hint)
            .then_with(|| a.group_id.cmp(&b.group_id))
    });
    warnings.sort();
    warnings.dedup();

    (groups_out, unassigned, jobs, warnings)
}

pub fn plan_grouping_from_inputs_v1(
    cfg: GroupingConfigV1,
    inputs: Vec<ImageRecordInputV1>,
) -> GroupingPlanV1 {
    let mut diagnostics = GroupingDiagnosticsV1 {
        version: 1,
        events: Vec::new(),
    };

    let (groups, unassigned, jobs, warnings) = match cfg.mode.trim().to_ascii_lowercase().as_str() {
        "exif_time" | "exif-time" => {
            let (g, u, j) = group_exif_time(&cfg, inputs, &mut diagnostics);
            (g, u, j, Vec::new())
        }
        "multi_camera_subdir" | "multi-camera-subdir" => {
            group_multi_camera_anchor_match(&cfg, inputs, "subdir", &mut diagnostics)
        }
        "multi_camera_filename_prefix" | "multi-camera-prefix" | "multi-camera-filename-prefix" => {
            group_multi_camera_anchor_match(&cfg, inputs, "filename_prefix", &mut diagnostics)
        }
        "fixed_count" | "fixed-count" => {
            let (g, u, j) = group_fixed_count(&cfg, inputs, &mut diagnostics);
            (g, u, j, Vec::new())
        }
        "content" | "content_time" => {
            let (g, u, j) = group_content_time(&cfg, inputs, &mut diagnostics);
            (g, u, j, Vec::new())
        }
        other => {
            diagnostics.events.push(GroupingDiagnosticEventV1 {
                kind: "error".to_string(),
                group_id: None,
                image: None,
                slot: None,
                message: format!("unsupported grouping mode '{other}'"),
            });
            (Vec::new(), Vec::new(), Vec::new(), Vec::new())
        }
    };

    let manifest = GroupingManifestV1 {
        version: 1,
        config: cfg,
        groups,
        unassigned,
        warnings,
    };

    GroupingPlanV1 {
        manifest,
        jobs,
        diagnostics,
    }
}

pub fn collect_image_records_from_paths_v1(
    input_root: &Path,
    mut paths_abs: Vec<PathBuf>,
    cfg: &GroupingConfigV1,
) -> Vec<ImageRecordInputV1> {
    paths_abs.sort();
    paths_abs.dedup();
    let mut out = Vec::with_capacity(paths_abs.len());
    for p in paths_abs {
        let rel = p
            .strip_prefix(input_root)
            .unwrap_or(p.as_path())
            .to_path_buf();
        let rel_path = normalize_rel_path_for_manifest(&rel);
        let (exif, _lens_profile) =
            panobella_core::input::summarize_input_metadata(p.as_path()).unwrap_or((None, None));
        let exif = exif.unwrap_or_default();
        let make = exif
            .make_name
            .as_deref()
            .unwrap_or("unknown_make")
            .to_string();
        let model = exif
            .model_name
            .as_deref()
            .unwrap_or("unknown_model")
            .to_string();
        let lens = exif
            .lens_model
            .as_deref()
            .unwrap_or("unknown_lens")
            .to_string();
        let camera_key = format!("{make}/{model}");
        let lens_key = lens;
        let capture_time = exif.capture_time.clone();

        let slot = match cfg.mode.trim().to_ascii_lowercase().as_str() {
            "multi_camera_subdir" | "multi-camera-subdir" => derive_slot_from_subdir(&rel_path),
            "multi_camera_filename_prefix"
            | "multi-camera-prefix"
            | "multi-camera-filename-prefix" => derive_slot_from_filename_prefix(cfg, &rel_path),
            _ => None,
        };

        out.push(ImageRecordInputV1 {
            abs_path: p,
            rel_path,
            capture_time,
            camera_key,
            lens_key,
            slot,
            exposure_value: None,
        });
    }
    out
}

pub fn jobs_from_manifest_v1(
    manifest: &GroupingManifestV1,
    input_root: &Path,
) -> anyhow::Result<Vec<JobPlanV1>> {
    anyhow::ensure!(
        manifest.version == 1,
        "unsupported grouping manifest version"
    );
    anyhow::ensure!(
        manifest.config.version == 1,
        "unsupported grouping config version"
    );
    anyhow::ensure!(input_root.is_dir(), "input_dir is not a directory");
    let mut jobs = Vec::with_capacity(manifest.groups.len());
    let mut seen_global_members: BTreeMap<String, String> = BTreeMap::new();
    for (i, g) in manifest.groups.iter().enumerate() {
        anyhow::ensure!(!g.id.trim().is_empty(), "group {} has an empty id", i + 1);
        let mut rels: Vec<String> = Vec::new();
        let mut group_members: BTreeSet<String> = BTreeSet::new();
        for (slot, v) in &g.slots {
            anyhow::ensure!(
                !slot.trim().is_empty(),
                "group '{}' contains an empty slot name",
                g.id
            );
            for p in v {
                let _ = validate_manifest_relative_path(input_root, p)?;
                anyhow::ensure!(
                    group_members.insert(p.clone()),
                    "group '{}' assigns image '{}' multiple times",
                    g.id,
                    p
                );
                if let Some(other_group) = seen_global_members.insert(p.clone(), g.id.clone()) {
                    anyhow::bail!(
                        "manifest image '{}' is assigned to multiple groups ('{}' and '{}')",
                        p,
                        other_group,
                        g.id
                    );
                }
                rels.push(p.clone());
            }
        }
        anyhow::ensure!(
            !rels.is_empty(),
            "group '{}' does not contain any assigned images",
            g.id
        );
        let mut abs: Vec<PathBuf> = Vec::with_capacity(rels.len());
        for rel in &rels {
            abs.push(validate_manifest_relative_path(input_root, rel)?);
        }
        // Bracket assignment map (rel -> bracket id).
        let mut bmap: BTreeMap<String, String> = BTreeMap::new();
        for b in &g.brackets {
            anyhow::ensure!(
                !b.id.trim().is_empty(),
                "group '{}' contains a bracket with an empty id",
                g.id
            );
            for p in &b.images {
                anyhow::ensure!(
                    group_members.contains(p),
                    "group '{}' bracket '{}' references image '{}' that is not assigned to the group",
                    g.id,
                    b.id,
                    p
                );
                anyhow::ensure!(
                    bmap.insert(p.clone(), b.id.clone()).is_none(),
                    "group '{}' assigns image '{}' to multiple brackets",
                    g.id,
                    p
                );
            }
        }
        let fallback = format!("pano_{:06}", i + 1);
        let src = g.name.as_deref().unwrap_or(fallback.as_str());
        jobs.push(JobPlanV1 {
            group_id: g.id.clone(),
            name_hint: sanitize_name_hint(src),
            inputs_abs: abs,
            bracket_ids_by_rel: bmap,
        });
    }
    Ok(jobs)
}

pub fn discover_images_under_dir(
    input_dir: &Path,
    pattern: &str,
    recursive: bool,
) -> anyhow::Result<Vec<PathBuf>> {
    let glob = globset::Glob::new(pattern)
        .with_context(|| format!("invalid pattern '{pattern}'"))?
        .compile_matcher();
    let mut paths: Vec<PathBuf> = Vec::new();
    if recursive {
        for ent in walkdir::WalkDir::new(input_dir)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !ent.file_type().is_file() {
                continue;
            }
            let p = ent.path();
            if glob.is_match(p.file_name().unwrap_or_default()) {
                paths.push(p.to_path_buf());
            }
        }
    } else {
        for ent in std::fs::read_dir(input_dir)
            .with_context(|| format!("read_dir {}", input_dir.display()))?
        {
            let ent = ent?;
            let p = ent.path();
            if p.is_file() && glob.is_match(p.file_name().unwrap_or_default()) {
                paths.push(p);
            }
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(rel: &str, ts: &str, cam: &str, lens: &str, slot: Option<&str>) -> ImageRecordInputV1 {
        ImageRecordInputV1 {
            abs_path: PathBuf::from(format!("/abs/{rel}")),
            rel_path: rel.to_string(),
            capture_time: Some(ts.to_string()),
            camera_key: cam.to_string(),
            lens_key: lens.to_string(),
            slot: slot.map(|s| s.to_string()),
            exposure_value: None,
        }
    }

    #[test]
    fn exif_time_groups_split_by_gap_and_identity() {
        let cfg = GroupingConfigV1 {
            mode: "exif_time".to_string(),
            pano_gap_seconds: 10,
            min_images: 2,
            ..Default::default()
        };
        let inputs = vec![
            rec("a1.jpg", "2026-03-08T10:00:00Z", "camA", "lens1", None),
            rec("a2.jpg", "2026-03-08T10:00:05Z", "camA", "lens1", None),
            rec("a3.jpg", "2026-03-08T10:00:30Z", "camA", "lens1", None),
            rec("b1.jpg", "2026-03-08T10:00:03Z", "camB", "lens1", None),
            rec("b2.jpg", "2026-03-08T10:00:06Z", "camB", "lens1", None),
        ];

        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        // camA: [a1,a2] group, a3 alone (too small) => unassigned
        // camB: [b1,b2] group
        assert_eq!(plan.manifest.groups.len(), 2);
        assert_eq!(plan.manifest.unassigned.len(), 1);
        let mut all: Vec<Vec<String>> = plan
            .manifest
            .groups
            .iter()
            .map(|g| g.slots.values().next().unwrap().clone())
            .collect();
        all.sort();
        assert_eq!(all[0], vec!["a1.jpg".to_string(), "a2.jpg".to_string()]);
        assert_eq!(all[1], vec!["b1.jpg".to_string(), "b2.jpg".to_string()]);
    }

    #[test]
    fn exif_time_is_deterministic_in_group_ids() {
        let cfg = GroupingConfigV1 {
            mode: "exif_time".to_string(),
            pano_gap_seconds: 60,
            min_images: 2,
            ..Default::default()
        };
        let inputs1 = vec![
            rec("x2.jpg", "2026-03-08T10:00:01Z", "camA", "lens1", None),
            rec("x1.jpg", "2026-03-08T10:00:00Z", "camA", "lens1", None),
        ];
        let inputs2 = vec![
            rec("x1.jpg", "2026-03-08T10:00:00Z", "camA", "lens1", None),
            rec("x2.jpg", "2026-03-08T10:00:01Z", "camA", "lens1", None),
        ];

        let p1 = plan_grouping_from_inputs_v1(cfg.clone(), inputs1);
        let p2 = plan_grouping_from_inputs_v1(cfg, inputs2);
        assert_eq!(p1.manifest.groups.len(), 1);
        assert_eq!(p2.manifest.groups.len(), 1);
        assert_eq!(p1.manifest.groups[0].id, p2.manifest.groups[0].id);
    }

    #[test]
    fn fixed_count_exact_multiple_forms_equal_groups_in_filename_order() {
        let cfg = GroupingConfigV1 {
            mode: "fixed_count".to_string(),
            fixed_count_size: Some(3),
            min_images: 2,
            ..Default::default()
        };
        // Deliberately out of filename order: grouping must sort by rel path.
        let inputs = vec![
            rec("c4.jpg", "2026-03-08T10:00:03Z", "camA", "lens1", None),
            rec("c1.jpg", "2026-03-08T10:00:00Z", "camA", "lens1", None),
            rec("c6.jpg", "2026-03-08T10:00:05Z", "camA", "lens1", None),
            rec("c3.jpg", "2026-03-08T10:00:02Z", "camA", "lens1", None),
            rec("c5.jpg", "2026-03-08T10:00:04Z", "camA", "lens1", None),
            rec("c2.jpg", "2026-03-08T10:00:01Z", "camA", "lens1", None),
        ];

        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        assert_eq!(plan.manifest.groups.len(), 2);
        assert!(plan.manifest.unassigned.is_empty());
        let members: Vec<Vec<String>> = plan
            .manifest
            .groups
            .iter()
            .map(|g| {
                g.slots
                    .get(default_single_slot_name().as_str())
                    .unwrap()
                    .clone()
            })
            .collect();
        assert_eq!(
            members,
            vec![
                vec![
                    "c1.jpg".to_string(),
                    "c2.jpg".to_string(),
                    "c3.jpg".to_string()
                ],
                vec![
                    "c4.jpg".to_string(),
                    "c5.jpg".to_string(),
                    "c6.jpg".to_string()
                ],
            ]
        );
        assert!(plan
            .diagnostics
            .events
            .iter()
            .all(|ev| ev.kind != "unassigned"));
        assert_eq!(
            plan.diagnostics
                .events
                .iter()
                .filter(|ev| ev.kind == "assigned")
                .count(),
            6
        );
    }

    #[test]
    fn fixed_count_remainder_is_kept_when_at_least_min_images() {
        let cfg = GroupingConfigV1 {
            mode: "fixed-count".to_string(),
            fixed_count_size: Some(3),
            min_images: 2,
            ..Default::default()
        };
        let inputs = (1..=5)
            .map(|i| {
                rec(
                    &format!("r{i}.jpg"),
                    &format!("2026-03-08T10:00:0{i}Z"),
                    "camA",
                    "lens1",
                    None,
                )
            })
            .collect();

        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        assert_eq!(plan.manifest.groups.len(), 2);
        assert!(plan.manifest.unassigned.is_empty());
        let sizes: Vec<usize> = plan
            .manifest
            .groups
            .iter()
            .map(|g| g.slots.values().next().unwrap().len())
            .collect();
        assert_eq!(sizes, vec![3, 2]);
    }

    #[test]
    fn fixed_count_remainder_below_min_images_is_rejected() {
        let cfg = GroupingConfigV1 {
            mode: "fixed_count".to_string(),
            fixed_count_size: Some(3),
            min_images: 2,
            ..Default::default()
        };
        let inputs = (1..=4)
            .map(|i| {
                rec(
                    &format!("s{i}.jpg"),
                    &format!("2026-03-08T10:00:0{i}Z"),
                    "camA",
                    "lens1",
                    None,
                )
            })
            .collect();

        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        assert_eq!(plan.manifest.groups.len(), 1);
        assert_eq!(plan.manifest.unassigned.len(), 1);
        assert_eq!(plan.manifest.unassigned[0].path, "s4.jpg");
        assert_eq!(plan.manifest.unassigned[0].reason, "remainder_too_small");
        assert!(plan
            .diagnostics
            .events
            .iter()
            .any(|ev| ev.kind == "unassigned" && ev.image.as_deref() == Some("s4.jpg")));
    }

    #[test]
    fn fixed_count_is_deterministic_under_input_reordering() {
        let cfg = GroupingConfigV1 {
            mode: "fixed_count".to_string(),
            fixed_count_size: Some(2),
            min_images: 1,
            ..Default::default()
        };
        let mk = |i: usize| {
            rec(
                &format!("d{i:02}.jpg"),
                &format!("2026-03-08T10:{:02}:00Z", i),
                "camA",
                "lens1",
                None,
            )
        };
        let mut inputs: Vec<ImageRecordInputV1> = (0..6).map(mk).collect();
        inputs.reverse();

        let p1 = plan_grouping_from_inputs_v1(cfg.clone(), inputs);
        let p2 = plan_grouping_from_inputs_v1(cfg, (0..6).map(mk).collect());
        assert_eq!(p1.manifest, p2.manifest);
        assert_eq!(p1.jobs.len(), 3);
    }

    #[test]
    fn fixed_count_without_size_is_a_reported_error() {
        let cfg = GroupingConfigV1 {
            mode: "fixed_count".to_string(),
            ..Default::default()
        };
        let inputs = vec![
            rec("a.jpg", "2026-03-08T10:00:00Z", "camA", "lens1", None),
            rec("b.jpg", "2026-03-08T10:00:01Z", "camA", "lens1", None),
        ];
        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        assert!(plan.manifest.groups.is_empty());
        assert!(plan.jobs.is_empty());
        assert!(plan
            .diagnostics
            .events
            .iter()
            .any(|ev| ev.kind == "error" && ev.message.contains("fixed_count_size")));
    }

    #[test]
    fn fixed_count_manifest_roundtrips_and_old_configs_still_parse() {
        let cfg = GroupingConfigV1 {
            mode: "fixed_count".to_string(),
            fixed_count_size: Some(2),
            min_images: 1,
            ..Default::default()
        };
        let inputs = vec![
            rec("a.jpg", "2026-03-08T10:00:00Z", "camA", "lens1", None),
            rec("b.jpg", "2026-03-08T10:00:01Z", "camA", "lens1", None),
            rec("c.jpg", "2026-03-08T10:00:02Z", "camA", "lens1", None),
        ];
        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        assert_eq!(plan.manifest.groups.len(), 2);

        let root = tempfile::tempdir().unwrap();
        for f in ["a.jpg", "b.jpg", "c.jpg"] {
            std::fs::write(root.path().join(f), b"x").unwrap();
        }

        // The generated manifest re-imports into the same jobs (manifest path).
        let json = serde_json::to_vec_pretty(&plan.manifest).unwrap();
        let parsed: GroupingManifestV1 = serde_json::from_slice(&json).unwrap();
        let jobs = jobs_from_manifest_v1(&parsed, root.path()).unwrap();
        assert_eq!(jobs.len(), plan.jobs.len());
        for (job, expected) in jobs.iter().zip(parsed.groups.iter()) {
            assert_eq!(job.group_id, expected.id);
            // Manifest jobs resolve rel paths against the input root.
            let expected_abs: Vec<PathBuf> = expected
                .slots
                .values()
                .flatten()
                .map(|rel| root.path().join(rel))
                .collect();
            assert_eq!(job.inputs_abs, expected_abs);
        }
        // Diagnostics derived from the manifest explain every assignment.
        let diags = diagnostics_from_manifest_v1(&parsed);
        assert_eq!(
            diags
                .events
                .iter()
                .filter(|ev| ev.kind == "manifest_assignment")
                .count(),
            3
        );

        // Backward compatibility: a pre-fixed-count manifest (no
        // fixed_count_size key) must keep parsing.
        let legacy_json = r#"{
  "version": 1,
  "config": {
    "version": 1,
    "mode": "exif_time",
    "pano_gap_seconds": 30,
    "clock_drift_seconds": 2,
    "min_images": 2,
    "filename_prefix_delimiters": "_-",
    "bracket_span_seconds": 5
  },
  "groups": [],
  "unassigned": [],
  "warnings": []
 }"#;
        let legacy: GroupingManifestV1 = serde_json::from_str(legacy_json).unwrap();
        assert!(legacy.config.fixed_count_size.is_none());
        // The content-detection threshold also defaults on legacy manifests.
        assert_eq!(
            legacy.config.content_gap_multiple,
            default_content_gap_multiple()
        );
    }

    fn content_cfg(multiple: u32) -> GroupingConfigV1 {
        GroupingConfigV1 {
            mode: "content".to_string(),
            min_images: 2,
            content_gap_multiple: multiple,
            ..Default::default()
        }
    }

    fn shot(rel: &str, ts: &str) -> ImageRecordInputV1 {
        rec(rel, ts, "camA", "lens1", None)
    }

    fn content_group_members(plan: &GroupingPlanV1) -> Vec<Vec<String>> {
        let mut groups: Vec<Vec<String>> = plan
            .manifest
            .groups
            .iter()
            .map(|g| {
                let mut v: Vec<String> = g.slots.values().flatten().cloned().collect();
                v.sort();
                v
            })
            .collect();
        groups.sort();
        groups
    }

    #[test]
    fn content_groups_even_interval_shots_into_one_panorama() {
        // Uniform 5s bracket cadence: no gap exceeds 3x the 5s median, so all
        // six shots form exactly one panorama.
        let inputs: Vec<ImageRecordInputV1> = (0..6)
            .map(|i| {
                shot(
                    &format!("e{i}.jpg"),
                    &format!("2026-03-08T10:00:{:02}Z", i * 5),
                )
            })
            .collect();
        let plan = plan_grouping_from_inputs_v1(content_cfg(3), inputs);
        assert_eq!(plan.manifest.groups.len(), 1);
        assert!(plan.manifest.unassigned.is_empty());
        assert_eq!(
            content_group_members(&plan),
            vec![vec![
                "e0.jpg".to_string(),
                "e1.jpg".to_string(),
                "e2.jpg".to_string(),
                "e3.jpg".to_string(),
                "e4.jpg".to_string(),
                "e5.jpg".to_string(),
            ]]
        );
    }

    #[test]
    fn content_splits_when_gap_exceeds_median_multiple() {
        // Two 4-shot panoramas, 60s between them. Median interval 5s, default
        // multiple 3 -> threshold 15s; the 60s gap splits.
        let mut inputs: Vec<ImageRecordInputV1> = (0..4)
            .map(|i| {
                shot(
                    &format!("a{i}.jpg"),
                    &format!("2026-03-08T10:00:{:02}Z", i * 5),
                )
            })
            .collect();
        inputs.extend((0..4).map(|i| {
            shot(
                &format!("b{i}.jpg"),
                &format!("2026-03-08T10:01:{:02}Z", i * 5),
            )
        }));
        let plan = plan_grouping_from_inputs_v1(content_cfg(3), inputs);
        assert_eq!(plan.manifest.groups.len(), 2);
        assert!(plan.manifest.unassigned.is_empty());
        assert_eq!(
            content_group_members(&plan),
            vec![
                vec![
                    "a0.jpg".to_string(),
                    "a1.jpg".to_string(),
                    "a2.jpg".to_string(),
                    "a3.jpg".to_string()
                ],
                vec![
                    "b0.jpg".to_string(),
                    "b1.jpg".to_string(),
                    "b2.jpg".to_string(),
                    "b3.jpg".to_string()
                ],
            ]
        );
        // The split is explained in the diagnostics with the threshold label.
        assert!(plan
            .diagnostics
            .events
            .iter()
            .any(|ev| ev.kind == "split" && ev.message.contains("3x median interval")));
    }

    #[test]
    fn content_honors_configured_gap_multiple() {
        // Gaps 4,4,4,20,4,4,4: median 4s. multiple 3 -> threshold 12 -> split
        // at the 20s gap. multiple 6 -> threshold 24 -> one panorama.
        let stamps = [0i64, 4, 8, 12, 32, 36, 40, 44];
        let mk = || {
            stamps
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    shot(
                        &format!("m{i}.jpg"),
                        &format!("2026-03-08T10:{:02}:{:02}Z", t / 60, t % 60),
                    )
                })
                .collect::<Vec<_>>()
        };
        let split = plan_grouping_from_inputs_v1(content_cfg(3), mk());
        assert_eq!(split.manifest.groups.len(), 2);
        assert_eq!(split.manifest.unassigned.len(), 0);

        let merged = plan_grouping_from_inputs_v1(content_cfg(6), mk());
        assert_eq!(merged.manifest.groups.len(), 1);
        assert_eq!(merged.manifest.unassigned.len(), 0);
    }

    #[test]
    fn content_split_is_strictly_greater_than_threshold() {
        let mk = |stamps: &[i64]| {
            stamps
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    shot(
                        &format!("g{i}.jpg"),
                        &format!("2026-03-08T10:{:02}:{:02}Z", t / 60, t % 60),
                    )
                })
                .collect::<Vec<_>>()
        };
        // Gaps 10,10,30,30,10: median 10s, multiple 3 -> threshold 30s. A gap
        // exactly AT the threshold stays together (split is strictly >).
        let at = plan_grouping_from_inputs_v1(content_cfg(3), mk(&[0, 10, 20, 50, 80, 90]));
        assert_eq!(at.manifest.groups.len(), 1);
        // One second past the threshold: splits.
        let past = plan_grouping_from_inputs_v1(content_cfg(3), mk(&[0, 10, 20, 50, 81, 91]));
        assert_eq!(past.manifest.groups.len(), 2);
    }

    #[test]
    fn content_unassigns_images_without_capture_times() {
        let mut no_time = shot("x1.jpg", "2026-03-08T10:00:00Z");
        no_time.capture_time = None;
        let inputs = vec![
            no_time,
            shot("x2.jpg", "2026-03-08T10:00:05Z"),
            shot("x3.jpg", "2026-03-08T10:00:10Z"),
        ];
        let plan = plan_grouping_from_inputs_v1(content_cfg(3), inputs);
        assert_eq!(plan.manifest.groups.len(), 1);
        assert_eq!(plan.manifest.unassigned.len(), 1);
        assert_eq!(plan.manifest.unassigned[0].path, "x1.jpg");
        assert_eq!(
            plan.manifest.unassigned[0].reason,
            "missing_or_unparseable_capture_time"
        );
    }

    #[test]
    fn content_is_deterministic_under_reordering_and_tied_timestamps() {
        // Tied timestamps exercise the rel-path tie-break; reversing the input
        // list must produce the identical manifest.
        let mk = || {
            vec![
                shot("t_b.jpg", "2026-03-08T10:00:00Z"),
                shot("t_a.jpg", "2026-03-08T10:00:00Z"),
                shot("t_c.jpg", "2026-03-08T10:00:02Z"),
                shot("t_d.jpg", "2026-03-08T10:00:04Z"),
            ]
        };
        let mut reversed = mk();
        reversed.reverse();
        let p1 = plan_grouping_from_inputs_v1(content_cfg(3), reversed);
        let p2 = plan_grouping_from_inputs_v1(content_cfg(3), mk());
        assert_eq!(p1.manifest, p2.manifest);
        assert_eq!(p1.jobs.len(), 1);
        // Tied timestamps sort by rel path inside the group.
        assert_eq!(
            p1.manifest.groups[0].slots.get("cam0").unwrap(),
            &vec![
                "t_a.jpg".to_string(),
                "t_b.jpg".to_string(),
                "t_c.jpg".to_string(),
                "t_d.jpg".to_string(),
            ]
        );
    }

    #[test]
    fn content_degenerate_zero_median_falls_back_to_pano_gap_seconds() {
        // Identical leading timestamps give a 0s median; the split then falls
        // back to the absolute pano_gap_seconds (default 30s), so the 60s gap
        // still splits and the zero-width run stays together.
        let inputs = vec![
            shot("z1.jpg", "2026-03-08T10:00:00Z"),
            shot("z2.jpg", "2026-03-08T10:00:00Z"),
            shot("z3.jpg", "2026-03-08T10:00:00Z"),
            shot("z4.jpg", "2026-03-08T10:01:00Z"),
        ];
        let plan = plan_grouping_from_inputs_v1(content_cfg(3), inputs);
        assert_eq!(plan.manifest.groups.len(), 1);
        assert_eq!(plan.manifest.unassigned.len(), 1);
        assert_eq!(plan.manifest.unassigned[0].reason, "group_too_small");
        // The fallback is documented in the diagnostics.
        assert!(plan
            .diagnostics
            .events
            .iter()
            .any(|ev| ev.kind.contains("assigned") && ev.message.contains("median interval is 0")));
    }

    #[test]
    fn content_rejects_non_positive_gap_multiple() {
        let inputs = vec![
            shot("q1.jpg", "2026-03-08T10:00:00Z"),
            shot("q2.jpg", "2026-03-08T10:00:05Z"),
        ];
        let plan = plan_grouping_from_inputs_v1(content_cfg(0), inputs);
        assert!(plan.manifest.groups.is_empty());
        assert!(plan.jobs.is_empty());
        assert!(plan
            .diagnostics
            .events
            .iter()
            .any(|ev| ev.kind == "error" && ev.message.contains("content_gap_multiple")));
    }

    #[test]
    fn content_manifest_roundtrips_with_threshold_omitted_at_default() {
        let cfg = content_cfg(default_content_gap_multiple());
        let inputs = vec![
            shot("r1.jpg", "2026-03-08T10:00:00Z"),
            shot("r2.jpg", "2026-03-08T10:00:05Z"),
        ];
        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        assert_eq!(plan.manifest.groups.len(), 1);

        let json = serde_json::to_vec_pretty(&plan.manifest).unwrap();
        // Default threshold is omitted so pre-content parsers keep working.
        assert!(!String::from_utf8(json.clone())
            .unwrap()
            .contains("content_gap_multiple"));
        let parsed: GroupingManifestV1 = serde_json::from_slice(&json).unwrap();
        assert_eq!(
            parsed.config.content_gap_multiple,
            default_content_gap_multiple()
        );

        // A non-default threshold serializes and survives the round-trip.
        let cfg5 = content_cfg(5);
        let plan5 = plan_grouping_from_inputs_v1(
            cfg5,
            vec![
                shot("r1.jpg", "2026-03-08T10:00:00Z"),
                shot("r2.jpg", "2026-03-08T10:00:05Z"),
            ],
        );
        let json5 = serde_json::to_string(&plan5.manifest).unwrap();
        assert!(json5.contains("content_gap_multiple"));
        let parsed5: GroupingManifestV1 = serde_json::from_str(&json5).unwrap();
        assert_eq!(parsed5.config.content_gap_multiple, 5);
    }

    #[test]
    fn multi_camera_subdir_anchor_matching_respects_drift_and_reports_missing() {
        let cfg = GroupingConfigV1 {
            mode: "multi-camera-subdir".to_string(),
            clock_drift_seconds: 2,
            min_images: 2,
            anchor_slot: Some("camA".to_string()),
            ..Default::default()
        };
        let inputs = vec![
            rec(
                "camA/a1.jpg",
                "2026-03-08T10:00:00Z",
                "camA",
                "lens",
                Some("camA"),
            ),
            rec(
                "camA/a2.jpg",
                "2026-03-08T10:00:10Z",
                "camA",
                "lens",
                Some("camA"),
            ),
            rec(
                "camB/b1.jpg",
                "2026-03-08T10:00:01Z",
                "camB",
                "lens",
                Some("camB"),
            ),
            // b2 is too far from a2 (drift=2s), should be unassigned
            rec(
                "camB/b2.jpg",
                "2026-03-08T10:00:20Z",
                "camB",
                "lens",
                Some("camB"),
            ),
        ];
        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        assert_eq!(plan.manifest.groups.len(), 1);
        assert_eq!(plan.manifest.unassigned.len(), 2);
        assert!(
            plan.manifest
                .unassigned
                .iter()
                .any(|u| u.path == "camB/b2.jpg"),
            "unassigned: {:?}",
            plan.manifest.unassigned
        );
        // First group should include both camA and camB.
        let g0 = &plan.manifest.groups[0];
        assert!(g0.slots.contains_key("camA"));
        assert!(g0.slots.contains_key("camB"));
        // Second anchor without a match should generate a warning even if the group is skipped.
        assert!(!plan.manifest.warnings.is_empty());
    }

    #[test]
    fn multi_camera_filename_prefix_derives_slots() {
        let cfg = GroupingConfigV1 {
            mode: "multi-camera-prefix".to_string(),
            filename_prefix_delimiters: "_-".to_string(),
            clock_drift_seconds: 1,
            min_images: 2,
            ..Default::default()
        };
        let inputs = vec![
            rec("a_0001.jpg", "2026-03-08T10:00:00Z", "cam", "lens", None),
            rec("b_0001.jpg", "2026-03-08T10:00:00Z", "cam", "lens", None),
        ];
        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        assert_eq!(plan.manifest.groups.len(), 1);
        let g = &plan.manifest.groups[0];
        assert!(g.slots.contains_key("a"));
        assert!(g.slots.contains_key("b"));
    }

    #[test]
    fn bracket_size_override_groups_by_bursts_and_is_deterministic() {
        let cfg = GroupingConfigV1 {
            mode: "exif_time".to_string(),
            pano_gap_seconds: 60,
            min_images: 4,
            bracket_size_override: Some(3),
            bracket_span_seconds: 2,
            ..Default::default()
        };
        let inputs = vec![
            rec("i1.jpg", "2026-03-08T10:00:00Z", "camA", "lens1", None),
            rec("i2.jpg", "2026-03-08T10:00:01Z", "camA", "lens1", None),
            rec("i3.jpg", "2026-03-08T10:00:02Z", "camA", "lens1", None),
            rec("i4.jpg", "2026-03-08T10:00:10Z", "camA", "lens1", None),
        ];
        let p1 = plan_grouping_from_inputs_v1(cfg.clone(), inputs.clone());
        let p2 = plan_grouping_from_inputs_v1(cfg, inputs);
        assert_eq!(p1.manifest.groups.len(), 1);
        assert_eq!(p1.manifest.groups[0].brackets.len(), 1);
        assert_eq!(p1.manifest.groups[0].brackets[0].images.len(), 3);
        assert_eq!(
            p1.manifest.groups[0].brackets[0].id,
            p2.manifest.groups[0].brackets[0].id
        );
        assert!(p1.diagnostics.events.iter().any(|ev| ev.kind == "assigned"));
    }

    #[test]
    fn bracket_size_override_can_skip_outlier_in_imperfect_burst() {
        let cfg = GroupingConfigV1 {
            mode: "exif_time".to_string(),
            pano_gap_seconds: 60,
            min_images: 6,
            bracket_size_override: Some(3),
            bracket_span_seconds: 30,
            ..Default::default()
        };
        let inputs = vec![
            rec("outlier.jpg", "2026-03-08T10:00:00Z", "camA", "lens1", None),
            rec("a1.jpg", "2026-03-08T10:00:05Z", "camA", "lens1", None),
            rec("a2.jpg", "2026-03-08T10:00:06Z", "camA", "lens1", None),
            rec("a3.jpg", "2026-03-08T10:00:07Z", "camA", "lens1", None),
            rec("b1.jpg", "2026-03-08T10:00:20Z", "camA", "lens1", None),
            rec("b2.jpg", "2026-03-08T10:00:21Z", "camA", "lens1", None),
            rec("b3.jpg", "2026-03-08T10:00:22Z", "camA", "lens1", None),
        ];

        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        let brackets = &plan.manifest.groups[0].brackets;
        assert_eq!(brackets.len(), 2);
        assert_eq!(brackets[0].images, vec!["a1.jpg", "a2.jpg", "a3.jpg"]);
        assert_eq!(brackets[1].images, vec!["b1.jpg", "b2.jpg", "b3.jpg"]);
        assert!(plan.diagnostics.events.iter().any(|ev| ev.image.as_deref()
            == Some("outlier.jpg")
            && ev.kind == "bracket_incomplete"));
    }

    #[test]
    fn jobs_from_manifest_roundtrips_brackets() {
        let cfg = GroupingConfigV1 {
            mode: "exif_time".to_string(),
            ..Default::default()
        };
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.jpg"), b"x").unwrap();

        let g = GroupingManifestGroupV1 {
            id: "gid".to_string(),
            name: Some("pano".to_string()),
            capture_time: None,
            slots: BTreeMap::from([(default_single_slot_name(), vec!["a.jpg".to_string()])]),
            brackets: vec![GroupingManifestBracketV1 {
                id: "bid".to_string(),
                images: vec!["a.jpg".to_string()],
            }],
        };
        let man = GroupingManifestV1 {
            version: 1,
            config: cfg,
            groups: vec![g],
            unassigned: Vec::new(),
            warnings: Vec::new(),
        };
        let jobs = jobs_from_manifest_v1(&man, root.path()).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(
            jobs[0].bracket_ids_by_rel.get("a.jpg").map(|s| s.as_str()),
            Some("bid")
        );
        assert_eq!(jobs[0].inputs_abs[0], root.path().join("a.jpg"));
    }

    #[test]
    fn jobs_from_manifest_rejects_paths_outside_input_root() {
        let cfg = GroupingConfigV1::default();
        let g = GroupingManifestGroupV1 {
            id: "gid".to_string(),
            name: Some("pano".to_string()),
            capture_time: None,
            slots: BTreeMap::from([(
                default_single_slot_name(),
                vec!["../escape.jpg".to_string()],
            )]),
            brackets: Vec::new(),
        };
        let man = GroupingManifestV1 {
            version: 1,
            config: cfg,
            groups: vec![g],
            unassigned: Vec::new(),
            warnings: Vec::new(),
        };
        let root = tempfile::tempdir().unwrap();
        let err = jobs_from_manifest_v1(&man, root.path()).unwrap_err();
        assert!(err.to_string().contains("inside input_dir"), "err={err:#}");
    }

    #[test]
    fn jobs_from_manifest_rejects_duplicate_members_across_groups() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.jpg"), b"x").unwrap();
        let cfg = GroupingConfigV1::default();
        let mk_group = |id: &str| GroupingManifestGroupV1 {
            id: id.to_string(),
            name: Some(id.to_string()),
            capture_time: None,
            slots: BTreeMap::from([(default_single_slot_name(), vec!["a.jpg".to_string()])]),
            brackets: Vec::new(),
        };
        let man = GroupingManifestV1 {
            version: 1,
            config: cfg,
            groups: vec![mk_group("g1"), mk_group("g2")],
            unassigned: Vec::new(),
            warnings: Vec::new(),
        };
        let err = jobs_from_manifest_v1(&man, root.path()).unwrap_err();
        assert!(err.to_string().contains("multiple groups"), "err={err:#}");
    }

    #[test]
    fn jobs_from_manifest_rejects_bracket_members_outside_group() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.jpg"), b"x").unwrap();
        std::fs::write(root.path().join("b.jpg"), b"x").unwrap();
        let cfg = GroupingConfigV1::default();
        let man = GroupingManifestV1 {
            version: 1,
            config: cfg,
            groups: vec![GroupingManifestGroupV1 {
                id: "g1".to_string(),
                name: Some("g1".to_string()),
                capture_time: None,
                slots: BTreeMap::from([(default_single_slot_name(), vec!["a.jpg".to_string()])]),
                brackets: vec![GroupingManifestBracketV1 {
                    id: "b1".to_string(),
                    images: vec!["b.jpg".to_string()],
                }],
            }],
            unassigned: Vec::new(),
            warnings: Vec::new(),
        };
        let err = jobs_from_manifest_v1(&man, root.path()).unwrap_err();
        assert!(
            err.to_string().contains("not assigned to the group"),
            "err={err:#}"
        );
    }

    #[test]
    fn diagnostics_from_manifest_preserves_explainability() {
        let cfg = GroupingConfigV1::default();
        let manifest = GroupingManifestV1 {
            version: 1,
            config: cfg,
            groups: vec![GroupingManifestGroupV1 {
                id: "g1".to_string(),
                name: Some("g1".to_string()),
                capture_time: Some("2026-01-01T00:00:00Z".to_string()),
                slots: BTreeMap::from([(default_single_slot_name(), vec!["a.jpg".to_string()])]),
                brackets: vec![GroupingManifestBracketV1 {
                    id: "br1".to_string(),
                    images: vec!["a.jpg".to_string()],
                }],
            }],
            unassigned: vec![GroupingUnassignedImageV1 {
                path: "x.jpg".to_string(),
                reason: "manual_unassigned".to_string(),
            }],
            warnings: vec!["warning text".to_string()],
        };
        let diagnostics = diagnostics_from_manifest_v1(&manifest);
        assert!(diagnostics
            .events
            .iter()
            .any(|ev| ev.kind == "manifest_assignment"));
        assert!(diagnostics
            .events
            .iter()
            .any(|ev| ev.kind == "manifest_bracket"));
        assert!(diagnostics
            .events
            .iter()
            .any(|ev| ev.kind == "manifest_unassigned"));
        assert!(diagnostics
            .events
            .iter()
            .any(|ev| ev.kind == "manifest_warning"));
    }

    #[test]
    fn grouping_manifest_rejects_unknown_fields_on_import() {
        // Contract: importing manifests must be strict (unknown fields fail clearly).
        let json = r#"{
  "version": 1,
  "config": {
    "version": 1,
    "mode": "exif_time",
    "pano_gap_seconds": 30,
    "clock_drift_seconds": 2,
    "min_images": 2,
    "filename_prefix_delimiters": "_-",
    "bracket_span_seconds": 5
  },
  "groups": [],
  "unassigned": [],
  "warnings": [],
  "unexpected_field": 123
 }"#;
        let err = serde_json::from_str::<GroupingManifestV1>(json).unwrap_err();
        assert!(
            err.to_string()
                .to_ascii_lowercase()
                .contains("unknown field"),
            "err={err}"
        );
    }

    // Windows takes the time zone from the system settings, not from `TZ`.
    #[cfg(not(windows))]
    #[test]
    fn dst_ambiguous_and_gap_times_record_warnings() {
        // Serialize TZ mutation: chrono's Local resolves through the process
        // environment, and other tests in this binary must not race on it.
        static TZ_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = TZ_LOCK.lock().unwrap();
        let prev_tz = std::env::var("TZ").ok();
        std::env::set_var("TZ", "America/New_York");

        let cfg = GroupingConfigV1 {
            mode: "exif_time".to_string(),
            naive_time_zone: "local".to_string(),
            pano_gap_seconds: 30,
            min_images: 1,
            ..Default::default()
        };
        // 2021-03-14 02:30 does not exist in America/New_York (spring forward).
        // 2021-11-07 01:30 occurs twice (fall back).
        let inputs = vec![
            rec("gap.jpg", "2021-03-14 02:30:00", "camA", "lens1", None),
            rec("amb.jpg", "2021-11-07 01:30:00", "camA", "lens1", None),
        ];
        let plan = plan_grouping_from_inputs_v1(cfg, inputs);

        let kinds: Vec<&str> = plan
            .diagnostics
            .events
            .iter()
            .map(|e| e.kind.as_str())
            .collect();
        assert!(
            kinds.contains(&"capture_time_ambiguity"),
            "expected capture-time ambiguity warnings, got {kinds:?}"
        );
        let messages: Vec<&str> = plan
            .diagnostics
            .events
            .iter()
            .filter(|e| e.kind == "capture_time_ambiguity")
            .map(|e| e.message.as_str())
            .collect();
        assert!(
            messages.iter().any(|m| m.contains("DST gap")),
            "expected a spring-forward gap warning: {messages:?}"
        );
        assert!(
            messages.iter().any(|m| m.contains("DST-ambiguous")),
            "expected a fall-back ambiguity warning: {messages:?}"
        );
        // Both images are accounted for: each either grouped or explicitly
        // unassigned, never silently mixed into one instant interpretation.
        let accounted = plan.manifest.groups.len() * 2 + plan.manifest.unassigned.len() >= 2;
        assert!(accounted, "images must remain accounted for");

        match prev_tz {
            Some(tz) => std::env::set_var("TZ", tz),
            None => std::env::remove_var("TZ"),
        }
    }

    #[test]
    fn equidistant_slot_match_pairs_with_later_anchor() {
        let cfg = GroupingConfigV1 {
            mode: "multi_camera_filename_prefix".to_string(),
            clock_drift_seconds: 60,
            min_images: 2,
            ..Default::default()
        };
        // Two anchors at t=0 and t=100; slot B has a single image exactly in
        // the middle (t=50). Slot C has one image per anchor.
        let inputs = vec![
            rec(
                "A_0.jpg",
                "2026-01-01T00:00:00Z",
                "camA",
                "lens1",
                Some("A"),
            ),
            rec(
                "A_100.jpg",
                "2026-01-01T00:01:40Z",
                "camA",
                "lens1",
                Some("A"),
            ),
            rec(
                "B_50.jpg",
                "2026-01-01T00:00:50Z",
                "camA",
                "lens1",
                Some("B"),
            ),
            rec(
                "C_0.jpg",
                "2026-01-01T00:00:00Z",
                "camA",
                "lens1",
                Some("C"),
            ),
            rec(
                "C_100.jpg",
                "2026-01-01T00:01:40Z",
                "camA",
                "lens1",
                Some("C"),
            ),
        ];
        let plan = plan_grouping_from_inputs_v1(cfg, inputs);

        assert_eq!(plan.manifest.groups.len(), 2, "two anchor groups");
        let b_of =
            |g: &GroupingManifestGroupV1| g.slots.get("B").map(|v| v.join(",")).unwrap_or_default();
        let first = &plan.manifest.groups[0];
        let second = &plan.manifest.groups[1];
        // The middle image pairs with the *later* anchor; the earlier group
        // misses slot B and records the deferral.
        assert_eq!(
            b_of(first),
            "",
            "earlier anchor must not steal the middle image"
        );
        assert_eq!(b_of(second), "B_50.jpg");
        assert!(plan
            .diagnostics
            .events
            .iter()
            .any(|e| e.kind == "slot_deferred"));
    }

    #[test]
    fn unknown_configured_anchor_slot_is_an_error() {
        let cfg = GroupingConfigV1 {
            mode: "multi_camera_filename_prefix".to_string(),
            anchor_slot: Some("does-not-exist".to_string()),
            ..Default::default()
        };
        let inputs = vec![
            rec(
                "A_0.jpg",
                "2026-01-01T00:00:00Z",
                "camA",
                "lens1",
                Some("A"),
            ),
            rec(
                "B_0.jpg",
                "2026-01-01T00:00:00Z",
                "camA",
                "lens1",
                Some("B"),
            ),
        ];
        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        assert!(
            plan.manifest.groups.is_empty(),
            "must refuse to guess an anchor"
        );
        assert!(plan
            .diagnostics
            .events
            .iter()
            .any(|e| e.kind == "error" && e.message.contains("anchor_slot")));
    }

    #[test]
    fn long_chain_group_span_is_flagged() {
        let cfg = GroupingConfigV1 {
            mode: "exif_time".to_string(),
            pano_gap_seconds: 10,
            min_images: 2,
            ..Default::default()
        };
        // Consecutive gaps of 8s chain 21 images into one group spanning 160s:
        // over 10x the configured gap, which must be surfaced.
        let inputs: Vec<ImageRecordInputV1> = (0..21)
            .map(|i| {
                let sec = i * 8;
                rec(
                    &format!("x{i:02}.jpg"),
                    &format!("2026-01-01T00:{:02}:{:02}Z", sec / 60, sec % 60),
                    "camA",
                    "lens1",
                    None,
                )
            })
            .collect();
        let plan = plan_grouping_from_inputs_v1(cfg, inputs);
        assert!(plan
            .diagnostics
            .events
            .iter()
            .any(|e| e.kind == "group_span_warning"));
    }
}
