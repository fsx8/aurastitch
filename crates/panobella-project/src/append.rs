use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

use crate::{remap_project_image_indices_inplace, PanobellaProjectV1};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdConflictStrategy {
    Fail,
    RenameIncoming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsConflictStrategy {
    Fail,
    KeepLocal,
    TakeIncoming,
}

#[derive(Debug, Clone)]
pub struct AppendProjectOptions {
    pub id_conflict: IdConflictStrategy,
    pub settings_conflict: SettingsConflictStrategy,
    /// If true, relative mask assets are copied into the destination project's `assets/`.
    pub copy_relative_mask_assets: bool,
    /// If true, relative `PatchSource::ExternalLayer` assets are copied into the destination.
    pub copy_relative_patch_assets: bool,
    /// If true, incoming relative input image paths are resolved to absolute paths when the
    /// source and destination project directories differ.
    pub resolve_incoming_relative_inputs_to_absolute: bool,
}

impl Default for AppendProjectOptions {
    fn default() -> Self {
        Self {
            id_conflict: IdConflictStrategy::Fail,
            settings_conflict: SettingsConflictStrategy::Fail,
            copy_relative_mask_assets: true,
            copy_relative_patch_assets: true,
            resolve_incoming_relative_inputs_to_absolute: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppendConflictV1 {
    pub field: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AppendProjectReportV1 {
    pub version: u32,
    pub appended_images: u32,
    #[serde(default)]
    pub image_id_map: BTreeMap<u32, u32>,
    #[serde(default)]
    pub renamed_lens_groups: BTreeMap<String, String>,
    #[serde(default)]
    pub renamed_lens_profiles: BTreeMap<String, String>,
    #[serde(default)]
    pub renamed_patches: BTreeMap<String, String>,
    #[serde(default)]
    pub copied_assets: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<AppendConflictV1>,
    /// Incoming sections this append implementation does not merge yet;
    /// recorded so the conservative-merge contract stays auditable.
    #[serde(default)]
    pub dropped_sections: Vec<String>,
    /// Duplicate straighten constraints skipped during the merge.
    #[serde(default)]
    pub deduplicated_straighten_constraints: u32,
}

fn unique_id_deterministic(base: &str, used: &BTreeSet<String>) -> String {
    if !used.contains(base) {
        return base.to_string();
    }
    let mut n = 2u32;
    loop {
        let cand = format!("{base}_{n}");
        if !used.contains(&cand) {
            return cand;
        }
        n = n.saturating_add(1);
    }
}

pub(crate) fn json_eq<T: serde::Serialize>(a: &T, b: &T) -> bool {
    match (serde_json::to_vec(a), serde_json::to_vec(b)) {
        (Ok(aa), Ok(bb)) => aa == bb,
        _ => false,
    }
}

fn sanitize_filename_component(s: &str) -> String {
    // Keep filenames portable and prevent path traversal.
    // Allow only a conservative ASCII subset.
    let mut out = String::new();
    for ch in s.chars() {
        if out.len() >= 64 {
            break;
        }
        let ok = matches!(ch, 'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.');
        if ok {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let out = out.trim_matches('.').trim_matches('_').to_string();
    if out.is_empty() {
        "asset".to_string()
    } else {
        out
    }
}

fn sanitize_extension(ext: &str) -> String {
    let mut out = String::new();
    for ch in ext.chars() {
        if out.len() >= 16 {
            break;
        }
        if matches!(ch, 'a'..='z' | 'A'..='Z' | '0'..='9') {
            out.push(ch.to_ascii_lowercase());
        }
    }
    if out.is_empty() {
        "bin".to_string()
    } else {
        out
    }
}

fn resolve_rel_path_to_abs(dir: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        dir.join(p)
    }
}

fn read_mtime_unix_sec(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

fn copy_asset_into_project_assets(
    dst_project_dir: &Path,
    src_abs: &Path,
    filename: &str,
) -> anyhow::Result<(PathBuf, String, Option<u64>)> {
    let bytes = panobella_core::input_guard::read_regular_file(src_abs)
        .with_context(|| format!("read asset {}", src_abs.display()))?;
    let mut hasher = sha2::Sha256::new();
    hasher.update(&bytes);
    let hash = hex::encode(hasher.finalize());

    let assets_dir = dst_project_dir.join("assets");
    std::fs::create_dir_all(&assets_dir)
        .with_context(|| format!("create {}", assets_dir.display()))?;

    // Enforce a safe single-path-component filename.
    let filename = Path::new(filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("asset.bin");
    let filename = sanitize_filename_component(filename);

    fn split_stem_ext(name: &str) -> (String, String) {
        if let Some((a, b)) = name.rsplit_once('.') {
            if !a.is_empty() && !b.is_empty() {
                return (a.to_string(), b.to_string());
            }
        }
        (name.to_string(), String::new())
    }

    let (stem, ext) = split_stem_ext(filename.as_str());
    let ext = sanitize_extension(ext.as_str());

    let mut n = 1u32;
    let (rel, abs) = loop {
        let cand = if n == 1 {
            if ext.is_empty() {
                stem.clone()
            } else {
                format!("{stem}.{ext}")
            }
        } else if ext.is_empty() {
            format!("{stem}_{n}")
        } else {
            format!("{stem}_{n}.{ext}")
        };
        let rel = PathBuf::from("assets").join(&cand);
        let abs = dst_project_dir.join(&rel);

        if abs.exists() {
            // If the existing asset has the same content, reuse it.
            if let Ok(existing) = std::fs::read(&abs) {
                let mut h = sha2::Sha256::new();
                h.update(&existing);
                let existing_hash = hex::encode(h.finalize());
                if existing_hash == hash {
                    break (rel, abs);
                }
            }
            n = n.saturating_add(1);
            continue;
        }

        break (rel, abs);
    };

    if !abs.exists() {
        std::fs::write(&abs, &bytes).with_context(|| format!("write asset {}", abs.display()))?;
    }
    Ok((rel, hash, read_mtime_unix_sec(src_abs)))
}

fn merge_metadata_field<T: Clone + PartialEq>(
    field: &str,
    local: &mut Option<T>,
    incoming: &Option<T>,
    strat: SettingsConflictStrategy,
    rep: &mut AppendProjectReportV1,
) -> anyhow::Result<()> {
    match (local.as_ref(), incoming.as_ref()) {
        (_, None) => Ok(()),
        (None, Some(v)) => {
            *local = Some(v.clone());
            Ok(())
        }
        (Some(lv), Some(iv)) => {
            if lv == iv {
                return Ok(());
            }
            match strat {
                SettingsConflictStrategy::Fail => {
                    rep.conflicts.push(AppendConflictV1 {
                        field: field.to_string(),
                        reason: "conflicting values".to_string(),
                    });
                    anyhow::bail!("append conflict: {field}");
                }
                SettingsConflictStrategy::KeepLocal => Ok(()),
                SettingsConflictStrategy::TakeIncoming => {
                    *local = Some(iv.clone());
                    Ok(())
                }
            }
        }
    }
}

fn merge_metadata(
    local: &mut crate::ProjectMetadataV1,
    incoming: &crate::ProjectMetadataV1,
    strat: SettingsConflictStrategy,
    rep: &mut AppendProjectReportV1,
) -> anyhow::Result<()> {
    merge_metadata_field("metadata.gps", &mut local.gps, &incoming.gps, strat, rep)?;
    merge_metadata_field(
        "metadata.heading_deg",
        &mut local.heading_deg,
        &incoming.heading_deg,
        strat,
        rep,
    )?;
    merge_metadata_field(
        "metadata.pitch_deg",
        &mut local.pitch_deg,
        &incoming.pitch_deg,
        strat,
        rep,
    )?;
    merge_metadata_field(
        "metadata.roll_deg",
        &mut local.roll_deg,
        &incoming.roll_deg,
        strat,
        rep,
    )?;
    Ok(())
}

fn merge_global_settings(
    local: &mut PanobellaProjectV1,
    incoming: &PanobellaProjectV1,
    strat: SettingsConflictStrategy,
    rep: &mut AppendProjectReportV1,
) -> anyhow::Result<()> {
    // Hard compatibility checks.
    if local.stitch_mode != incoming.stitch_mode {
        rep.conflicts.push(AppendConflictV1 {
            field: "stitch_mode".to_string(),
            reason: format!(
                "incompatible stitch_mode (local={} incoming={})",
                local.stitch_mode.as_str(),
                incoming.stitch_mode.as_str()
            ),
        });
        anyhow::bail!("cannot append projects with different stitch_mode");
    }
    if local.stitch_mode == panobella_core::types::StitchMode::PlanarMosaic
        && local.planar.transform_model != incoming.planar.transform_model
    {
        rep.conflicts.push(AppendConflictV1 {
            field: "planar.transform_model".to_string(),
            reason: "incompatible planar transform_model".to_string(),
        });
        anyhow::bail!("cannot append planar projects with different transform_model");
    }

    // Metadata is safe to merge field-by-field.
    merge_metadata(&mut local.metadata, &incoming.metadata, strat, rep)?;

    // Pixel-affecting settings: default is strict; keep local unless explicitly set.
    for field in [
        "photometric",
        "output",
        "color_management",
        "editor",
        "parallax",
        "planar",
    ] {
        let differs = match field {
            "photometric" => !json_eq(&local.photometric, &incoming.photometric),
            "output" => !json_eq(&local.output, &incoming.output),
            "color_management" => !json_eq(&local.color_management, &incoming.color_management),
            "editor" => !json_eq(&local.editor, &incoming.editor),
            "parallax" => !json_eq(&local.parallax, &incoming.parallax),
            "planar" => !json_eq(&local.planar, &incoming.planar),
            _ => false,
        };
        if !differs {
            continue;
        }
        match strat {
            SettingsConflictStrategy::Fail => {
                rep.conflicts.push(AppendConflictV1 {
                    field: field.to_string(),
                    reason: "conflicting values".to_string(),
                });
                anyhow::bail!("append conflict: {field}");
            }
            SettingsConflictStrategy::KeepLocal => {}
            SettingsConflictStrategy::TakeIncoming => match field {
                "photometric" => local.photometric = incoming.photometric.clone(),
                "output" => local.output = incoming.output.clone(),
                "color_management" => local.color_management = incoming.color_management.clone(),
                "editor" => local.editor = incoming.editor.clone(),
                "parallax" => local.parallax = incoming.parallax.clone(),
                "planar" => local.planar = incoming.planar.clone(),
                _ => {}
            },
        }
    }

    Ok(())
}

fn merge_control_point_assistant_settings(
    local: &mut crate::ControlPointAssistantSettingsV1,
    incoming: &crate::ControlPointAssistantSettingsV1,
    strat: SettingsConflictStrategy,
    rep: &mut AppendProjectReportV1,
) -> anyhow::Result<()> {
    // Scalar settings: resolve with the chosen strategy.
    let differs = local.exclude_from_mask_red != incoming.exclude_from_mask_red
        || local.mask_red_threshold != incoming.mask_red_threshold
        || local.missing_pairs_cap != incoming.missing_pairs_cap
        || !local
            .sensitivity_preset
            .trim()
            .eq_ignore_ascii_case(incoming.sensitivity_preset.trim());
    if differs {
        match strat {
            SettingsConflictStrategy::Fail => {
                rep.conflicts.push(AppendConflictV1 {
                    field: "control_point_assistant".to_string(),
                    reason: "conflicting values".to_string(),
                });
                anyhow::bail!("append conflict: control_point_assistant");
            }
            SettingsConflictStrategy::KeepLocal => {}
            SettingsConflictStrategy::TakeIncoming => {
                local.exclude_from_mask_red = incoming.exclude_from_mask_red;
                local.mask_red_threshold = incoming.mask_red_threshold;
                local.missing_pairs_cap = incoming.missing_pairs_cap;
                local.sensitivity_preset = incoming.sensitivity_preset.clone();
            }
        }
    }

    // Exclusion rectangles: merge additively (deterministic), de-duping exact matches.
    for (&image_id, rects) in &incoming.exclusion_rects {
        let entry = local.exclusion_rects.entry(image_id).or_default();
        let mut used: BTreeSet<(u32, u32, u32, u32)> =
            entry.iter().map(|r| (r.x, r.y, r.w, r.h)).collect();
        for r in rects {
            let key = (r.x, r.y, r.w, r.h);
            if used.insert(key) {
                entry.push(r.clone());
            }
        }
        entry.sort_by_key(|a| (a.x, a.y, a.w, a.h));
    }

    Ok(())
}

fn merge_control_points(
    local: &mut Option<panobella_core::control_points::ControlPoints>,
    mut incoming: Option<panobella_core::control_points::ControlPoints>,
    rep: &mut AppendProjectReportV1,
) -> anyhow::Result<()> {
    let Some(incoming) = incoming.as_mut() else {
        return Ok(());
    };
    match (local.as_mut(), incoming) {
        (None, inc) => {
            *local = Some(inc.clone());
            Ok(())
        }
        (
            Some(panobella_core::control_points::ControlPoints::V1(lv)),
            panobella_core::control_points::ControlPoints::V1(iv),
        ) => {
            lv.points.extend(iv.points.clone());
            Ok(())
        }
        (
            Some(panobella_core::control_points::ControlPoints::V2(lv)),
            panobella_core::control_points::ControlPoints::V2(iv),
        ) => {
            // Ensure unique IDs deterministically.
            let mut used: BTreeSet<String> = lv.points.iter().map(|p| p.id.clone()).collect();
            let mut id_map: BTreeMap<String, String> = BTreeMap::new();

            for p in &iv.points {
                if used.contains(&p.id) {
                    let new_id = unique_id_deterministic(&p.id, &used);
                    id_map.insert(p.id.clone(), new_id.clone());
                    used.insert(new_id);
                } else {
                    used.insert(p.id.clone());
                }
            }

            let mut points = iv.points.clone();
            for p in &mut points {
                if let Some(new_id) = id_map.get(&p.id).cloned() {
                    p.id = new_id;
                }
                if let Some(link) = p.linked_to.as_ref().cloned() {
                    if let Some(new_link) = id_map.get(&link).cloned() {
                        p.linked_to = Some(new_link);
                    }
                }
            }
            lv.points.extend(points);
            Ok(())
        }
        (Some(_), _) => {
            rep.conflicts.push(AppendConflictV1 {
                field: "control_points".to_string(),
                reason: "incompatible control point versions".to_string(),
            });
            anyhow::bail!("append conflict: control_points version mismatch");
        }
    }
}

/// Append/merge `incoming` into `local`.
///
/// This is deterministic and aims to be conservative: incompatible global settings fail by
/// default; ID conflicts either fail or rename the incoming object IDs.
pub fn append_project_into(
    local_project_path: &Path,
    local: &mut PanobellaProjectV1,
    incoming_project_path: &Path,
    incoming: &PanobellaProjectV1,
    opts: &AppendProjectOptions,
) -> anyhow::Result<AppendProjectReportV1> {
    // The merge is transactional: on any failure the in-memory project is
    // restored and asset files already copied into the destination are
    // removed, so a partial merge never persists.
    let snapshot = local.clone();
    let mut copied_for_rollback: Vec<PathBuf> = Vec::new();
    match append_project_into_inner(
        local_project_path,
        local,
        incoming_project_path,
        incoming,
        opts,
        &mut copied_for_rollback,
    ) {
        Ok(rep) => Ok(rep),
        Err(e) => {
            *local = snapshot;
            for p in &copied_for_rollback {
                let _ = std::fs::remove_file(p);
            }
            Err(e)
        }
    }
}

fn append_project_into_inner(
    local_project_path: &Path,
    local: &mut PanobellaProjectV1,
    incoming_project_path: &Path,
    incoming: &PanobellaProjectV1,
    opts: &AppendProjectOptions,
    copied_for_rollback: &mut Vec<PathBuf>,
) -> anyhow::Result<AppendProjectReportV1> {
    local
        .validate_basic()
        .with_context(|| "invalid destination project".to_string())?;
    incoming
        .validate_basic()
        .with_context(|| "invalid incoming project".to_string())?;

    let local_dir = local_project_path
        .parent()
        .unwrap_or_else(|| Path::new("."));
    let incoming_dir = incoming_project_path
        .parent()
        .unwrap_or_else(|| Path::new("."));

    let mut rep = AppendProjectReportV1 {
        version: 1,
        ..Default::default()
    };

    merge_global_settings(local, incoming, opts.settings_conflict, &mut rep)?;

    // Build image id remap (incoming old -> local new).
    let base_offset = local.images.len() as u32;
    for img in &incoming.images {
        rep.image_id_map.insert(img.id, base_offset + img.id);
    }

    // Merge lens groups.
    let mut used_lens_group_ids: BTreeSet<String> =
        local.lens_groups.iter().map(|g| g.id.clone()).collect();
    let mut lens_group_id_map: BTreeMap<String, String> = BTreeMap::new();
    for g in &incoming.lens_groups {
        if let Some(existing) = local.lens_groups.iter().find(|x| x.id == g.id) {
            if existing == g {
                lens_group_id_map.insert(g.id.clone(), g.id.clone());
                continue;
            }
            match opts.id_conflict {
                IdConflictStrategy::Fail => {
                    rep.conflicts.push(AppendConflictV1 {
                        field: format!("lens_groups[{}]", g.id),
                        reason: "duplicate id with differing payload".to_string(),
                    });
                    anyhow::bail!("append conflict: lens_groups id {}", g.id);
                }
                IdConflictStrategy::RenameIncoming => {
                    let new_id = unique_id_deterministic(&g.id, &used_lens_group_ids);
                    used_lens_group_ids.insert(new_id.clone());
                    lens_group_id_map.insert(g.id.clone(), new_id.clone());
                    let mut cloned = g.clone();
                    cloned.id = new_id.clone();
                    local.lens_groups.push(cloned);
                    rep.renamed_lens_groups.insert(g.id.clone(), new_id);
                }
            }
        } else {
            used_lens_group_ids.insert(g.id.clone());
            lens_group_id_map.insert(g.id.clone(), g.id.clone());
            local.lens_groups.push(g.clone());
        }
    }

    // Merge lens profiles.
    let mut used_profile_ids: BTreeSet<String> =
        local.lens_profiles.iter().map(|p| p.id.clone()).collect();
    let mut lens_profile_id_map: BTreeMap<String, String> = BTreeMap::new();
    for p in &incoming.lens_profiles {
        if let Some(existing) = local.lens_profiles.iter().find(|x| x.id == p.id) {
            if existing == p {
                lens_profile_id_map.insert(p.id.clone(), p.id.clone());
                continue;
            }
            match opts.id_conflict {
                IdConflictStrategy::Fail => {
                    rep.conflicts.push(AppendConflictV1 {
                        field: format!("lens_profiles[{}]", p.id),
                        reason: "duplicate id with differing payload".to_string(),
                    });
                    anyhow::bail!("append conflict: lens_profiles id {}", p.id);
                }
                IdConflictStrategy::RenameIncoming => {
                    let new_id = unique_id_deterministic(&p.id, &used_profile_ids);
                    used_profile_ids.insert(new_id.clone());
                    lens_profile_id_map.insert(p.id.clone(), new_id.clone());
                    let mut cloned = p.clone();
                    cloned.id = new_id.clone();
                    local.lens_profiles.push(cloned);
                    rep.renamed_lens_profiles.insert(p.id.clone(), new_id);
                }
            }
        } else {
            used_profile_ids.insert(p.id.clone());
            lens_profile_id_map.insert(p.id.clone(), p.id.clone());
            local.lens_profiles.push(p.clone());
        }
    }

    // Merge lens profile bindings.
    for (gid, binding) in &incoming.lens_profile_bindings {
        let mapped_gid = lens_group_id_map
            .get(gid)
            .cloned()
            .unwrap_or_else(|| gid.clone());
        let mapped_profile = lens_profile_id_map
            .get(binding.profile_id.as_str())
            .cloned()
            .unwrap_or_else(|| binding.profile_id.clone());
        let mut cloned = binding.clone();
        cloned.profile_id = mapped_profile;

        if let Some(existing) = local.lens_profile_bindings.get(&mapped_gid) {
            if existing == &cloned {
                continue;
            }
            match opts.settings_conflict {
                SettingsConflictStrategy::Fail => {
                    rep.conflicts.push(AppendConflictV1 {
                        field: format!("lens_profile_bindings[{mapped_gid}]"),
                        reason: "conflicting binding".to_string(),
                    });
                    anyhow::bail!("append conflict: lens_profile_bindings[{mapped_gid}]");
                }
                SettingsConflictStrategy::KeepLocal => continue,
                SettingsConflictStrategy::TakeIncoming => {
                    local.lens_profile_bindings.insert(mapped_gid, cloned);
                }
            }
        } else {
            local.lens_profile_bindings.insert(mapped_gid, cloned);
        }
    }

    // Merge persisted lens DB decisions.
    for (gid, decision) in &incoming.lens_db_decisions {
        let mapped_gid = lens_group_id_map
            .get(gid)
            .cloned()
            .unwrap_or_else(|| gid.clone());
        if let Some(existing) = local.lens_db_decisions.get(&mapped_gid) {
            if existing == decision {
                continue;
            }
            match opts.settings_conflict {
                SettingsConflictStrategy::Fail => {
                    rep.conflicts.push(AppendConflictV1 {
                        field: format!("lens_db_decisions[{mapped_gid}]"),
                        reason: "conflicting lens DB decision".to_string(),
                    });
                    anyhow::bail!("append conflict: lens_db_decisions[{mapped_gid}]");
                }
                SettingsConflictStrategy::KeepLocal => continue,
                SettingsConflictStrategy::TakeIncoming => {
                    local.lens_db_decisions.insert(mapped_gid, decision.clone());
                }
            }
        } else {
            local.lens_db_decisions.insert(mapped_gid, decision.clone());
        }
    }

    // Merge patches (remap image ids and ensure unique patch IDs).
    let mut used_patch_ids: BTreeSet<String> = local.patches.iter().map(|p| p.id.clone()).collect();
    for mut p in incoming.patches.clone() {
        // Patch ID uniqueness.
        if used_patch_ids.contains(&p.id) {
            match opts.id_conflict {
                IdConflictStrategy::Fail => {
                    rep.conflicts.push(AppendConflictV1 {
                        field: format!("patches[{}]", p.id),
                        reason: "duplicate patch id".to_string(),
                    });
                    anyhow::bail!("append conflict: patch id {}", p.id);
                }
                IdConflictStrategy::RenameIncoming => {
                    let base = p.id.clone();
                    let new_id = unique_id_deterministic(&base, &used_patch_ids);
                    rep.renamed_patches.insert(base, new_id.clone());
                    p.id = new_id;
                }
            }
        }
        used_patch_ids.insert(p.id.clone());

        // Remap image IDs inside patch sources.
        if let panobella_core::patch::PatchSource::Image { image_id, .. } = &mut p.source {
            if let Some(new_id) = rep.image_id_map.get(image_id).copied() {
                *image_id = new_id;
            } else {
                p.enabled = false;
            }
        }

        // Copy external layer assets if requested.
        if let panobella_core::patch::PatchSource::ExternalLayer {
            rgb_path,
            alpha_path,
            rgb_content_hash,
            alpha_content_hash,
            hash_algorithm,
            hash_mtime,
            ..
        } = &mut p.source
        {
            if opts.copy_relative_patch_assets {
                if !rgb_path.is_absolute() {
                    let src_abs = incoming_dir.join(&rgb_path);
                    let ext = src_abs
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("bin");
                    let safe_id = sanitize_filename_component(p.id.as_str());
                    let mut hasher = sha2::Sha256::new();
                    hasher.update(p.id.as_bytes());
                    let id_hash = hex::encode(hasher.finalize());
                    let id_hash8 = id_hash.get(0..8).unwrap_or("00000000");
                    let fname = format!("patch_{safe_id}_{id_hash8}_rgb.{ext}");
                    let (rel, hash, mtime) =
                        copy_asset_into_project_assets(local_dir, &src_abs, &fname)?;
                    *rgb_path = rel;
                    *rgb_content_hash = Some(hash);
                    *hash_algorithm = "sha256-full".to_string();
                    *hash_mtime = mtime;
                    rep.copied_assets
                        .push(rgb_path.to_string_lossy().to_string());
                    copied_for_rollback.push(local_dir.join(&*rgb_path));
                }
                if let Some(ap) = alpha_path.as_mut() {
                    if !ap.is_absolute() {
                        let src_abs = incoming_dir.join(&*ap);
                        let ext = src_abs
                            .extension()
                            .and_then(|s| s.to_str())
                            .unwrap_or("bin");
                        let safe_id = sanitize_filename_component(p.id.as_str());
                        let mut hasher = sha2::Sha256::new();
                        hasher.update(p.id.as_bytes());
                        let id_hash = hex::encode(hasher.finalize());
                        let id_hash8 = id_hash.get(0..8).unwrap_or("00000000");
                        let fname = format!("patch_{safe_id}_{id_hash8}_alpha.{ext}");
                        let (rel, hash, mtime) =
                            copy_asset_into_project_assets(local_dir, &src_abs, &fname)?;
                        *ap = rel;
                        *alpha_content_hash = Some(hash);
                        *hash_algorithm = "sha256-full".to_string();
                        *hash_mtime = mtime;
                        rep.copied_assets.push(ap.to_string_lossy().to_string());
                        copied_for_rollback.push(local_dir.join(&*ap));
                    }
                }
            } else {
                // Always resolve to absolute if relative and destination differs.
                if !rgb_path.is_absolute() && incoming_dir != local_dir {
                    *rgb_path = resolve_rel_path_to_abs(incoming_dir, rgb_path);
                }
                if let Some(ap) = alpha_path.as_mut() {
                    if !ap.is_absolute() && incoming_dir != local_dir {
                        *ap = resolve_rel_path_to_abs(incoming_dir, ap);
                    }
                }
            }
        }

        local.patches.push(p);
    }

    // Clone incoming project and remap image-indexed structures (masks, CPs, etc.).
    let mut incoming_remapped = incoming.clone();
    remap_project_image_indices_inplace(&mut incoming_remapped, &rep.image_id_map);

    // Merge control point assistant settings + exclusion regions (now already remapped).
    merge_control_point_assistant_settings(
        &mut local.control_point_assistant,
        &incoming_remapped.control_point_assistant,
        opts.settings_conflict,
        &mut rep,
    )?;

    // Merge control points (now already remapped).
    merge_control_points(
        &mut local.control_points,
        incoming_remapped.control_points.clone(),
        &mut rep,
    )?;

    // Merge straighten constraints (deduplicated: constraints the local
    // project already carries are skipped, not appended twice).
    if let Some(inc) = incoming_remapped.straighten_constraints.clone() {
        if !inc.is_empty() {
            let local_list = local.straighten_constraints.get_or_insert_with(Vec::new);
            for c in inc {
                if local_list.iter().any(|l| json_eq(l, &c)) {
                    rep.deduplicated_straighten_constraints =
                        rep.deduplicated_straighten_constraints.saturating_add(1);
                    continue;
                }
                local_list.push(c);
            }
        }
    }

    // Record sections this append implementation does not merge yet so the
    // conservative-merge contract stays auditable (dropped, not silently lost).
    {
        let non_default_metadata_placement = !json_eq(
            &incoming.metadata_placement,
            &crate::MetadataPlacementSettingsV1::default(),
        );
        for (present, name) in [
            (!incoming.response_curves.is_empty(), "response_curves"),
            (
                !incoming.lens_group_response_curves.is_empty(),
                "lens_group_response_curves",
            ),
            (
                !incoming.image_response_curves.is_empty(),
                "image_response_curves",
            ),
            (
                !incoming.lens_group_camera_overrides.is_empty(),
                "lens_group_camera_overrides",
            ),
            (non_default_metadata_placement, "metadata_placement"),
            (incoming.sequence.is_some(), "sequence"),
        ] {
            if present && !rep.dropped_sections.iter().any(|s| s == name) {
                rep.dropped_sections.push(name.to_string());
            }
        }
    }

    // Merge rig.
    match (&mut local.rig, incoming_remapped.rig.as_ref()) {
        (None, Some(r)) => {
            local.rig = Some(r.clone());
        }
        (Some(_), Some(_)) => {
            rep.conflicts.push(AppendConflictV1 {
                field: "rig".to_string(),
                reason: "both projects define a rig".to_string(),
            });
            anyhow::bail!("append conflict: both projects define a rig");
        }
        (_, None) => {}
    }

    // Merge masks (copy assets if needed).
    for (new_id, mut mr) in incoming_remapped.masks {
        if opts.copy_relative_mask_assets {
            if !mr.path.is_absolute() {
                let src_abs = incoming_dir.join(&mr.path);
                let ext = src_abs
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("png");
                let fname = format!("mask_{new_id}.{ext}");
                let (rel, hash, _mtime) =
                    copy_asset_into_project_assets(local_dir, &src_abs, &fname)?;
                mr.path = rel;
                mr.content_hash = Some(hash);
                rep.copied_assets
                    .push(mr.path.to_string_lossy().to_string());
                copied_for_rollback.push(local_dir.join(&mr.path));
            }
        } else if !mr.path.is_absolute() && incoming_dir != local_dir {
            mr.path = resolve_rel_path_to_abs(incoming_dir, &mr.path);
        }
        local.masks.insert(new_id, mr);
    }

    // Merge images.
    for mut img in incoming.images.clone() {
        let new_id = base_offset + img.id;
        img.id = new_id;
        if let Some(gid) = img.lens_group_id.as_ref().cloned() {
            if let Some(mapped) = lens_group_id_map.get(&gid).cloned() {
                img.lens_group_id = Some(mapped);
            }
        }
        if opts.resolve_incoming_relative_inputs_to_absolute
            && !img.image.path.is_absolute()
            && incoming_dir != local_dir
        {
            img.image.path = resolve_rel_path_to_abs(incoming_dir, &img.image.path);
        }
        local.images.push(img);
        rep.appended_images += 1;
    }

    // Merge optimize settings (conservative default).
    // - If the destination has no optimize block, adopt the incoming one.
    // - Otherwise, keep local unless explicitly taking incoming.
    if let Some(inc) = incoming_remapped.optimize.as_ref() {
        match local.optimize.as_mut() {
            None => local.optimize = Some(inc.clone()),
            Some(loc) => {
                if !json_eq(loc, inc) {
                    match opts.settings_conflict {
                        SettingsConflictStrategy::TakeIncoming => {
                            *loc = inc.clone();
                        }
                        SettingsConflictStrategy::Fail => {
                            rep.conflicts.push(AppendConflictV1 {
                                field: "optimize".to_string(),
                                reason: "conflicting values".to_string(),
                            });
                            anyhow::bail!("append conflict: optimize");
                        }
                        SettingsConflictStrategy::KeepLocal => {}
                    }
                }
            }
        }
    }

    // Merge stitch_params (image-indexed internals already remapped).
    // These are not treated as hard conflicts; we keep local by default.
    if let Some(inc) = incoming_remapped.stitch_params.as_ref() {
        match local.stitch_params.as_mut() {
            None => local.stitch_params = Some(inc.clone()),
            Some(loc) => {
                if !json_eq(loc, inc) {
                    match opts.settings_conflict {
                        SettingsConflictStrategy::TakeIncoming => {
                            *loc = inc.clone();
                        }
                        SettingsConflictStrategy::Fail => {
                            rep.conflicts.push(AppendConflictV1 {
                                field: "stitch_params".to_string(),
                                reason: "conflicting values".to_string(),
                            });
                            anyhow::bail!("append conflict: stitch_params");
                        }
                        SettingsConflictStrategy::KeepLocal => {}
                    }
                }
            }
        }
    }

    // Normalize for stable save.
    local.normalize_for_save();
    local.validate_basic()?;
    Ok(rep)
}
