use std::{collections::BTreeMap, path::Path};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct CameraIdentityAliasV1 {
    #[serde(default)]
    pub make: Option<String>,
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CameraSensorDbEntryV1 {
    pub stable_id: String,
    pub make: String,
    pub model: String,
    pub sensor_width_mm: f64,
    pub sensor_height_mm: f64,
    #[serde(default)]
    pub aliases: Vec<CameraIdentityAliasV1>,
    /// Provenance flag: [`crate::factory_db::FACTORY_PROVENANCE`] ("factory")
    /// for the bundled factory entries; `None` for user entries. The field is
    /// omitted when serializing user entries, so user DB files serialize
    /// exactly as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CameraSensorDbV1 {
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<CameraSensorDbEntryV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct CameraSensorDbEntryV0 {
    pub stable_id: String,
    pub make: String,
    pub model: String,
    pub sensor_width_mm: f64,
    pub sensor_height_mm: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
struct CameraSensorDbV0 {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<CameraSensorDbEntryV0>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct CameraMetadataOverrideV1 {
    #[serde(default)]
    pub camera_make: Option<String>,
    #[serde(default)]
    pub camera_model: Option<String>,
    #[serde(default)]
    pub lens_name: Option<String>,
    #[serde(default)]
    pub sensor_width_mm: Option<f64>,
    #[serde(default)]
    pub sensor_height_mm: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct CameraSensorDbLookupMatch<'a> {
    pub entry: &'a CameraSensorDbEntryV1,
    pub payload_hash: String,
}

impl CameraMetadataOverrideV1 {
    pub fn is_empty(&self) -> bool {
        self.camera_make.is_none()
            && self.camera_model.is_none()
            && self.lens_name.is_none()
            && self.sensor_width_mm.is_none()
            && self.sensor_height_mm.is_none()
    }

    pub fn validate_basic(&self, context: &str) -> anyhow::Result<()> {
        if let Some(width) = self.sensor_width_mm {
            if !(width.is_finite() && width > 0.0) {
                anyhow::bail!("{context}.sensor_width_mm must be finite and > 0");
            }
        }
        if let Some(height) = self.sensor_height_mm {
            if !(height.is_finite() && height > 0.0) {
                anyhow::bail!("{context}.sensor_height_mm must be finite and > 0");
            }
        }
        if self.sensor_width_mm.is_some() != self.sensor_height_mm.is_some() {
            anyhow::bail!("{context} must set both sensor_width_mm and sensor_height_mm together");
        }
        Ok(())
    }
}

impl CameraSensorDbEntryV1 {
    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.stable_id.trim().is_empty() {
            anyhow::bail!("camera DB entry stable_id must be non-empty");
        }
        if !(self.sensor_width_mm.is_finite() && self.sensor_width_mm > 0.0) {
            anyhow::bail!(
                "camera DB entry '{}' sensor_width_mm must be finite and > 0",
                self.stable_id
            );
        }
        if !(self.sensor_height_mm.is_finite() && self.sensor_height_mm > 0.0) {
            anyhow::bail!(
                "camera DB entry '{}' sensor_height_mm must be finite and > 0",
                self.stable_id
            );
        }
        if normalize_lookup_token(&self.make).is_empty() {
            anyhow::bail!(
                "camera DB entry '{}' make must be non-empty",
                self.stable_id
            );
        }
        if normalize_lookup_token(&self.model).is_empty() {
            anyhow::bail!(
                "camera DB entry '{}' model must be non-empty",
                self.stable_id
            );
        }
        for alias in &self.aliases {
            if normalize_lookup_token(&alias.model).is_empty() {
                anyhow::bail!(
                    "camera DB entry '{}' contains an empty alias model",
                    self.stable_id
                );
            }
        }
        if let Some(provenance) = self.provenance.as_deref() {
            if normalize_lookup_token(provenance).is_empty() {
                anyhow::bail!(
                    "camera DB entry '{}' provenance must be non-empty",
                    self.stable_id
                );
            }
        }
        Ok(())
    }

    pub fn payload_hash(&self) -> anyhow::Result<String> {
        let mut normalized = self.clone();
        normalize_entry(&mut normalized);
        let bytes = serde_json::to_vec(&normalized).context("serialize camera DB entry")?;
        let digest = sha2::Sha256::digest(bytes);
        Ok(hex::encode(digest))
    }
}

impl CameraSensorDbV1 {
    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("read camera DB {}", path.display()))?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .with_context(|| format!("parse camera DB {}", path.display()))?;
        // Prefer the v1 parse; only migrate through v0 when the file really is
        // v0-shaped (a missing/mistyped version on a v1 file must not silently
        // drop v1-only fields like `aliases`).
        let version = value.get("version").and_then(|v| v.as_u64());
        let mut db = match version {
            Some(1) => serde_json::from_value(value)
                .with_context(|| format!("parse camera DB v1 {}", path.display()))?,
            None | Some(0) => {
                // A v1-shaped file parses fine as v1 (defaults fill v1-only
                // fields); finish the implicit migration by bumping the
                // version. Otherwise it is a true v0 file: migrate lossily.
                if let Ok(mut db) = serde_json::from_value::<CameraSensorDbV1>(value.clone()) {
                    db.version = 1;
                    db
                } else {
                    let legacy: CameraSensorDbV0 = serde_json::from_value(value)
                        .with_context(|| format!("parse camera DB v0 {}", path.display()))?;
                    legacy.migrate_to_v1()
                }
            }
            Some(other) => anyhow::bail!("unsupported camera DB version {other} (supports v1)"),
        };
        db.validate_basic()?;
        db.normalize_for_save();
        Ok(db)
    }

    pub fn save_json(&self, path: &Path) -> anyhow::Result<()> {
        self.validate_basic()?;
        let mut normalized = self.clone();
        normalized.normalize_for_save();
        let bytes = serde_json::to_vec_pretty(&normalized).context("serialize camera DB")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        std::fs::write(path, bytes).with_context(|| format!("write camera DB {}", path.display()))
    }

    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.version != 1 {
            anyhow::bail!(
                "unsupported camera DB version {} (supports v1)",
                self.version
            );
        }
        let mut ids = std::collections::BTreeSet::new();
        for entry in &self.entries {
            entry.validate_basic()?;
            if !ids.insert(entry.stable_id.clone()) {
                anyhow::bail!("duplicate camera DB stable_id '{}'", entry.stable_id);
            }
        }
        Ok(())
    }

    pub fn normalize_for_save(&mut self) {
        for entry in &mut self.entries {
            normalize_entry(entry);
        }
        self.entries.sort_by(|a, b| a.stable_id.cmp(&b.stable_id));
    }

    pub fn lookup(
        &self,
        make: Option<&str>,
        model: Option<&str>,
    ) -> anyhow::Result<Option<CameraSensorDbLookupMatch<'_>>> {
        Ok(
            match self.lookup_with_policy(make, model, CameraDbModelOnlyFallbackPolicy::Deny)? {
                CameraSensorDbLookupOutcome::Matched(m) => Some(m),
                _ => None,
            },
        )
    }

    /// Lookup with an explicit policy for the model-only fallback and an
    /// unambiguous outcome. Multiple exact make+model matches yield
    /// [`CameraSensorDbLookupOutcome::Ambiguous`] instead of silently picking
    /// the lowest `stable_id`; the model-only fallback (which can apply a
    /// different make's sensor data) must be explicitly allowed.
    pub fn lookup_with_policy(
        &self,
        make: Option<&str>,
        model: Option<&str>,
        fallback: CameraDbModelOnlyFallbackPolicy,
    ) -> anyhow::Result<CameraSensorDbLookupOutcome<'_>> {
        let make = make.map(normalize_lookup_token);
        let model = model.map(normalize_lookup_token);
        let Some(model) = model.filter(|value| !value.is_empty()) else {
            return Ok(CameraSensorDbLookupOutcome::NoMatch);
        };

        fn to_match(
            entry: &CameraSensorDbEntryV1,
        ) -> anyhow::Result<CameraSensorDbLookupMatch<'_>> {
            Ok(CameraSensorDbLookupMatch {
                entry,
                payload_hash: entry.payload_hash()?,
            })
        }

        if let Some(make) = make.as_ref().filter(|value| !value.is_empty()) {
            let mut exact = self
                .entries
                .iter()
                .filter(|entry| entry_matches(entry, Some(make.as_str()), model.as_str()))
                .collect::<Vec<_>>();
            exact.sort_by(|a, b| a.stable_id.cmp(&b.stable_id));
            match exact.len() {
                0 => {}
                1 => return Ok(CameraSensorDbLookupOutcome::Matched(to_match(exact[0])?)),
                _ => {
                    return Ok(CameraSensorDbLookupOutcome::Ambiguous(
                        exact
                            .iter()
                            .map(|entry| to_match(entry))
                            .collect::<anyhow::Result<Vec<_>>>()?,
                    ))
                }
            }
        }

        // Model-only fallback. Under Deny it may only apply sensor data whose
        // recorded make agrees with the queried make (or when no make is
        // known at all), so a *different* make's sensor data can never be
        // applied by accident; Allow restores the unrestricted fallback.
        let mut by_model = self
            .entries
            .iter()
            .filter(|entry| entry_matches(entry, None, model.as_str()))
            .collect::<Vec<_>>();
        by_model.sort_by(|a, b| a.stable_id.cmp(&b.stable_id));
        if let Some(make) = make.as_ref().filter(|value| !value.is_empty()) {
            if fallback == CameraDbModelOnlyFallbackPolicy::Deny {
                by_model.retain(|entry| camera_make_matches(&entry.make, make));
            }
        }
        match by_model.len() {
            0 => {}
            1 => return Ok(CameraSensorDbLookupOutcome::Matched(to_match(by_model[0])?)),
            _ => {
                return Ok(CameraSensorDbLookupOutcome::Ambiguous(
                    by_model
                        .iter()
                        .map(|entry| to_match(entry))
                        .collect::<anyhow::Result<Vec<_>>>()?,
                ))
            }
        }

        Ok(CameraSensorDbLookupOutcome::NoMatch)
    }
}

/// Policy for the model-only camera DB fallback (applying sensor data for a
/// matching model from a *different* make after the make+model lookup missed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraDbModelOnlyFallbackPolicy {
    /// Default: only make+model matches may apply sensor data.
    Deny,
    /// Explicitly allow the model-only fallback.
    Allow,
}

/// Explicit camera sensor DB lookup outcome.
#[derive(Debug, Clone)]
pub enum CameraSensorDbLookupOutcome<'a> {
    Matched(CameraSensorDbLookupMatch<'a>),
    /// Multiple candidate entries matched; no silent pick.
    Ambiguous(Vec<CameraSensorDbLookupMatch<'a>>),
    NoMatch,
}

impl CameraSensorDbV0 {
    fn migrate_to_v1(self) -> CameraSensorDbV1 {
        let mut db = CameraSensorDbV1 {
            version: 1,
            entries: self
                .entries
                .into_iter()
                .map(|entry| CameraSensorDbEntryV1 {
                    stable_id: entry.stable_id,
                    make: entry.make,
                    model: entry.model,
                    sensor_width_mm: entry.sensor_width_mm,
                    sensor_height_mm: entry.sensor_height_mm,
                    aliases: Vec::new(),
                    provenance: None,
                })
                .collect(),
        };
        db.normalize_for_save();
        db
    }
}

pub fn load_or_create_global_camera_sensor_db(
    path_override: Option<&Path>,
) -> anyhow::Result<CameraSensorDbV1> {
    let path = match path_override {
        Some(path) => path.to_path_buf(),
        None => crate::global_db::default_camera_sensor_db_path()?,
    };
    if path.is_file() {
        return CameraSensorDbV1::load_json(&path);
    }
    crate::global_db::ensure_parent_dir(&path)?;
    let db = seed_camera_sensor_db();
    db.save_json(&path)?;
    Ok(db)
}

pub fn seed_camera_sensor_db() -> CameraSensorDbV1 {
    let mut db = CameraSensorDbV1 {
        version: 1,
        entries: vec![
            CameraSensorDbEntryV1 {
                stable_id: "aura-auracam-9000".to_string(),
                make: "Aura Imaging".to_string(),
                model: "AuraCam 9000".to_string(),
                sensor_width_mm: 36.0,
                sensor_height_mm: 24.0,
                aliases: vec![CameraIdentityAliasV1 {
                    make: Some("Aura".to_string()),
                    model: "AuraCam 9000".to_string(),
                }],
                provenance: None,
            },
            CameraSensorDbEntryV1 {
                stable_id: "canon-eos-r5".to_string(),
                make: "Canon".to_string(),
                model: "EOS R5".to_string(),
                sensor_width_mm: 36.0,
                sensor_height_mm: 24.0,
                aliases: vec![CameraIdentityAliasV1 {
                    make: Some("Canon".to_string()),
                    model: "Canon EOS R5".to_string(),
                }],
                provenance: None,
            },
            CameraSensorDbEntryV1 {
                stable_id: "sony-ilce-7rm5".to_string(),
                make: "Sony".to_string(),
                model: "ILCE-7RM5".to_string(),
                sensor_width_mm: 35.7,
                sensor_height_mm: 23.8,
                aliases: vec![
                    CameraIdentityAliasV1 {
                        make: Some("SONY".to_string()),
                        model: "ILCE-7RM5".to_string(),
                    },
                    CameraIdentityAliasV1 {
                        make: Some("Sony Corporation".to_string()),
                        model: "ILCE-7RM5".to_string(),
                    },
                ],
                provenance: None,
            },
        ],
    };
    db.normalize_for_save();
    db
}

pub fn resolve_project_camera_metadata(
    project: &mut crate::AuraProjectV1,
    db: &CameraSensorDbV1,
    image_ids: Option<&[u32]>,
    fallback_policy: CameraDbModelOnlyFallbackPolicy,
) -> anyhow::Result<()> {
    // Consult the merged user+factory camera DB (see [`crate::factory_db`]):
    // bundled factory camera entries (one-shot 360 rigs) fill the gaps while
    // user entries override factory entries on identity-key conflict, so
    // lookups for user DBs behave exactly as before.
    let merged_db = crate::factory_db::merged_camera_db(db);
    let db = &merged_db;
    let selected = image_ids.map(|ids| {
        ids.iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
    });
    let group_overrides = project.lens_group_camera_overrides.clone();
    for image in &mut project.images {
        if let Some(selected) = selected.as_ref() {
            if !selected.contains(&image.id) {
                continue;
            }
        }
        image.exif = resolve_image_camera_metadata(
            image.source_metadata.as_ref(),
            image.lens_group_id.as_deref(),
            image.camera_metadata_override.as_ref(),
            &group_overrides,
            db,
            fallback_policy,
        )?;
    }
    Ok(())
}

pub fn resolve_image_camera_metadata(
    source_metadata: Option<&aurastitch_core::exif::ExifSummary>,
    lens_group_id: Option<&str>,
    image_override: Option<&CameraMetadataOverrideV1>,
    group_overrides: &BTreeMap<String, CameraMetadataOverrideV1>,
    db: &CameraSensorDbV1,
    fallback_policy: CameraDbModelOnlyFallbackPolicy,
) -> anyhow::Result<Option<aurastitch_core::exif::ExifSummary>> {
    let group_override = lens_group_id.and_then(|group_id| group_overrides.get(group_id));
    if let Some(override_value) = group_override {
        override_value.validate_basic("lens_group_camera_overrides")?;
    }
    if let Some(override_value) = image_override {
        override_value.validate_basic("camera_metadata_override")?;
    }

    let has_any_inputs = source_metadata.is_some()
        || group_override.is_some_and(|value| !value.is_empty())
        || image_override.is_some_and(|value| !value.is_empty());
    if !has_any_inputs {
        return Ok(None);
    }

    let mut resolved = source_metadata
        .cloned()
        .unwrap_or_default()
        .with_missing_source();
    if let Some(source) = source_metadata {
        resolved = source.clone();
        resolved.matched_camera_sensor_db = None;
    }

    let lookup_make = image_override
        .and_then(|value| value.camera_make.clone())
        .or_else(|| group_override.and_then(|value| value.camera_make.clone()))
        .or_else(|| resolved.make_name.clone());
    let lookup_model = image_override
        .and_then(|value| value.camera_model.clone())
        .or_else(|| group_override.and_then(|value| value.camera_model.clone()))
        .or_else(|| resolved.model_name.clone());

    match db.lookup_with_policy(
        lookup_make.as_deref(),
        lookup_model.as_deref(),
        fallback_policy,
    )? {
        CameraSensorDbLookupOutcome::Matched(matched) => {
            resolved.matched_camera_sensor_db = Some(aurastitch_core::exif::CameraSensorDbMatch {
                stable_id: matched.entry.stable_id.clone(),
                payload_hash: matched.payload_hash,
            });

            if image_override
                .and_then(|value| value.camera_make.as_ref())
                .is_none()
                && group_override
                    .and_then(|value| value.camera_make.as_ref())
                    .is_none()
            {
                resolved.make_name = Some(matched.entry.make.clone());
                resolved.provenance.make_name =
                    aurastitch_core::exif::MetadataValueSource::Database;
            }
            if image_override
                .and_then(|value| value.camera_model.as_ref())
                .is_none()
                && group_override
                    .and_then(|value| value.camera_model.as_ref())
                    .is_none()
            {
                resolved.model_name = Some(matched.entry.model.clone());
                resolved.provenance.model_name =
                    aurastitch_core::exif::MetadataValueSource::Database;
            }
            if resolved.sensor_width_mm.is_none() {
                resolved.sensor_width_mm = Some(matched.entry.sensor_width_mm);
                resolved.provenance.sensor_width_mm =
                    aurastitch_core::exif::MetadataValueSource::Database;
            }
            if resolved.sensor_height_mm.is_none() {
                resolved.sensor_height_mm = Some(matched.entry.sensor_height_mm);
                resolved.provenance.sensor_height_mm =
                    aurastitch_core::exif::MetadataValueSource::Database;
            }
        }
        CameraSensorDbLookupOutcome::Ambiguous(candidates) => {
            tracing::warn!(
                candidates = %candidates
                    .iter()
                    .map(|c| c.entry.stable_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                "ambiguous camera DB match; skipping sensor data instead of guessing"
            );
        }
        CameraSensorDbLookupOutcome::NoMatch => {}
    }

    if let Some(override_value) = group_override {
        apply_override(&mut resolved, override_value);
    }
    if let Some(override_value) = image_override {
        apply_override(&mut resolved, override_value);
    }

    if let Some(make) = resolved.make_name.take() {
        resolved.make_name = Some(aurastitch_core::exif::normalize_camera_make(make));
    }
    if let Some(model) = resolved.model_name.take() {
        resolved.model_name = Some(aurastitch_core::exif::normalize_camera_model(model));
    }
    if let Some(lens) = resolved.lens_model.take() {
        resolved.lens_model = Some(aurastitch_core::exif::normalize_lens_model(lens));
    }

    aurastitch_core::exif::derive_35mm_equivalent_from_sensor(&mut resolved);
    Ok(Some(resolved))
}

fn apply_override(
    resolved: &mut aurastitch_core::exif::ExifSummary,
    override_value: &CameraMetadataOverrideV1,
) {
    if let Some(make) = override_value.camera_make.clone() {
        resolved.make_name = Some(make);
        resolved.provenance.make_name = aurastitch_core::exif::MetadataValueSource::Override;
    }
    if let Some(model) = override_value.camera_model.clone() {
        resolved.model_name = Some(model);
        resolved.provenance.model_name = aurastitch_core::exif::MetadataValueSource::Override;
    }
    if let Some(lens) = override_value.lens_name.clone() {
        resolved.lens_model = Some(lens);
        resolved.provenance.lens_model = aurastitch_core::exif::MetadataValueSource::Override;
    }
    if let Some(width) = override_value.sensor_width_mm {
        resolved.sensor_width_mm = Some(width);
        resolved.provenance.sensor_width_mm = aurastitch_core::exif::MetadataValueSource::Override;
    }
    if let Some(height) = override_value.sensor_height_mm {
        resolved.sensor_height_mm = Some(height);
        resolved.provenance.sensor_height_mm = aurastitch_core::exif::MetadataValueSource::Override;
    }
}

fn normalize_entry(entry: &mut CameraSensorDbEntryV1) {
    entry.make = aurastitch_core::exif::normalize_camera_make(entry.make.clone());
    entry.model = aurastitch_core::exif::normalize_camera_model(entry.model.clone());
    entry.aliases.sort();
    for alias in &mut entry.aliases {
        alias.make = alias
            .make
            .clone()
            .map(aurastitch_core::exif::normalize_camera_make);
        alias.model = aurastitch_core::exif::normalize_camera_model(alias.model.clone());
    }
}

fn normalize_lookup_token(value: &str) -> String {
    aurastitch_core::exif::normalize_optional_string(value)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Compare a recorded make against a queried make using the canonical camera
/// make form, so vendor-string variants ("Sony Corporation" vs "Sony") match.
fn camera_make_matches(recorded: &str, queried: &str) -> bool {
    aurastitch_core::exif::normalize_camera_make(recorded.to_string()).eq_ignore_ascii_case(
        &aurastitch_core::exif::normalize_camera_make(queried.to_string()),
    )
}

fn entry_matches(entry: &CameraSensorDbEntryV1, make: Option<&str>, model: &str) -> bool {
    if normalize_lookup_token(&entry.model) == model {
        return make.is_none_or(|make| camera_make_matches(&entry.make, make));
    }
    entry.aliases.iter().any(|alias| {
        normalize_lookup_token(&alias.model) == model
            && make.is_none_or(|make| {
                alias
                    .make
                    .as_deref()
                    .map(|alias_make| camera_make_matches(alias_make, make))
                    .unwrap_or_default()
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source_metadata() -> aurastitch_core::exif::ExifSummary {
        aurastitch_core::exif::ExifSummary {
            has_exif: true,
            make_name: Some("Sony Corporation".to_string()),
            model_name: Some("ILCE-7RM5".to_string()),
            lens_model: Some("FE 24-70mm F2.8 GM II".to_string()),
            focal_length_mm: Some(24.0),
            provenance: aurastitch_core::exif::ExifSummaryProvenance {
                make_name: aurastitch_core::exif::MetadataValueSource::Exif,
                model_name: aurastitch_core::exif::MetadataValueSource::Exif,
                lens_model: aurastitch_core::exif::MetadataValueSource::Exif,
                focal_length_mm: aurastitch_core::exif::MetadataValueSource::Exif,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn camera_db_roundtrip_is_deterministic() {
        let db = seed_camera_sensor_db();
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("camera-db.json");
        db.save_json(&path).unwrap();
        let a = std::fs::read_to_string(&path).unwrap();
        db.save_json(&path).unwrap();
        let b = std::fs::read_to_string(&path).unwrap();
        assert_eq!(a, b);
        let loaded = CameraSensorDbV1::load_json(&path).unwrap();
        assert_eq!(loaded, db);
    }

    /// User entries serialize exactly as before the factory DB landed: the
    /// `provenance` field is omitted for user entries (it only carries a
    /// value on bundled factory entries).
    #[test]
    fn user_entries_omit_factory_only_fields() {
        let db = seed_camera_sensor_db();
        let text = String::from_utf8(serde_json::to_vec_pretty(&db).unwrap()).unwrap();
        assert!(!text.contains("provenance"));
    }

    #[test]
    fn camera_db_model_only_fallback_for_different_make_requires_opt_in() {
        let db = CameraSensorDbV1 {
            version: 1,
            entries: vec![CameraSensorDbEntryV1 {
                stable_id: "nikon-z8".to_string(),
                make: "Nikon".to_string(),
                model: "ILCE-7RM5".to_string(),
                aliases: Vec::new(),
                sensor_width_mm: 36.0,
                sensor_height_mm: 24.0,
                provenance: None,
            }],
        };

        // A Fujifilm make hint with a model string that only exists under
        // other makes must not pick up their sensor data unless the fallback
        // is explicitly allowed.
        let denied = db
            .lookup_with_policy(
                Some("Fujifilm"),
                Some("ILCE-7RM5"),
                CameraDbModelOnlyFallbackPolicy::Deny,
            )
            .unwrap();
        assert!(matches!(denied, CameraSensorDbLookupOutcome::NoMatch));

        let allowed = db
            .lookup_with_policy(
                Some("Fujifilm"),
                Some("ILCE-7RM5"),
                CameraDbModelOnlyFallbackPolicy::Allow,
            )
            .unwrap();
        match allowed {
            CameraSensorDbLookupOutcome::Matched(m) => {
                assert_eq!(m.entry.stable_id, "nikon-z8");
            }
            other => panic!("expected a matched wrong-make fallback, got {other:?}"),
        }
    }

    #[test]
    fn camera_db_ambiguous_model_match_is_explicit() {
        let mut db = seed_camera_sensor_db();
        db.entries.push(CameraSensorDbEntryV1 {
            stable_id: "nikon-z8".to_string(),
            make: "Nikon".to_string(),
            model: "ILCE-7RM5".to_string(),
            aliases: Vec::new(),
            sensor_width_mm: 36.0,
            sensor_height_mm: 24.0,
            provenance: None,
        });
        db.normalize_for_save();

        // No make hint + two candidate models: explicit ambiguity instead of a
        // silent stable_id pick.
        let outcome = db
            .lookup_with_policy(
                None,
                Some("ILCE-7RM5"),
                CameraDbModelOnlyFallbackPolicy::Allow,
            )
            .unwrap();
        match outcome {
            CameraSensorDbLookupOutcome::Ambiguous(candidates) => {
                let ids: Vec<_> = candidates
                    .iter()
                    .map(|c| c.entry.stable_id.as_str())
                    .collect();
                assert_eq!(ids, ["nikon-z8", "sony-ilce-7rm5"]);
            }
            other => panic!("expected ambiguous outcome, got {other:?}"),
        }
    }

    #[test]
    fn resolve_image_camera_metadata_skips_wrong_make_sensor_data_by_default() {
        let mut db = seed_camera_sensor_db();
        db.entries.push(CameraSensorDbEntryV1 {
            stable_id: "nikon-z8".to_string(),
            make: "Nikon".to_string(),
            model: "ILCE-7RM5".to_string(),
            aliases: Vec::new(),
            sensor_width_mm: 36.0,
            sensor_height_mm: 24.0,
            provenance: None,
        });
        db.normalize_for_save();

        // EXIF claims a Fujifilm body but only a Nikon entry carries this
        // model string. The default (Deny) policy must not apply a different
        // make's sensor data.
        let mut db = CameraSensorDbV1 {
            version: 1,
            entries: vec![CameraSensorDbEntryV1 {
                stable_id: "nikon-z8".to_string(),
                make: "Nikon".to_string(),
                model: "ILCE-7RM5".to_string(),
                aliases: Vec::new(),
                sensor_width_mm: 36.0,
                sensor_height_mm: 24.0,
                provenance: None,
            }],
        };
        db.normalize_for_save();
        let mut exif = source_metadata();
        exif.make_name = Some("Fujifilm".to_string());
        let resolved = resolve_image_camera_metadata(
            Some(&exif),
            None,
            None,
            &BTreeMap::new(),
            &db,
            CameraDbModelOnlyFallbackPolicy::Deny,
        )
        .unwrap()
        .unwrap();
        assert!(resolved.matched_camera_sensor_db.is_none());
        assert_eq!(resolved.sensor_width_mm, None);

        // Opting in restores the fallback.
        let resolved = resolve_image_camera_metadata(
            Some(&exif),
            None,
            None,
            &BTreeMap::new(),
            &db,
            CameraDbModelOnlyFallbackPolicy::Allow,
        )
        .unwrap()
        .unwrap();
        assert!(resolved.matched_camera_sensor_db.is_some());
    }

    #[test]
    fn camera_db_lookup_prefers_exact_make_and_model() {
        let db = seed_camera_sensor_db();
        let matched = db
            .lookup(Some("Sony Corporation"), Some("ILCE-7RM5"))
            .unwrap();
        assert_eq!(matched.unwrap().entry.stable_id, "sony-ilce-7rm5");
    }

    #[test]
    fn resolve_image_camera_metadata_applies_db_sensor_size() {
        let db = seed_camera_sensor_db();
        let resolved = resolve_image_camera_metadata(
            Some(&source_metadata()),
            None,
            None,
            &BTreeMap::new(),
            &db,
            CameraDbModelOnlyFallbackPolicy::Deny,
        )
        .unwrap()
        .unwrap();
        assert_eq!(resolved.make_name.as_deref(), Some("Sony"));
        assert_eq!(
            resolved.provenance.make_name,
            aurastitch_core::exif::MetadataValueSource::Database
        );
        assert_eq!(resolved.sensor_width_mm, Some(35.7));
        assert_eq!(resolved.sensor_height_mm, Some(23.8));
        assert!(resolved.focal_length_35mm.unwrap() > 20.0);
        assert_eq!(
            resolved
                .matched_camera_sensor_db
                .as_ref()
                .map(|m| m.stable_id.as_str()),
            Some("sony-ilce-7rm5")
        );
    }

    #[test]
    fn resolve_image_camera_metadata_applies_overrides_after_db_match() {
        let db = seed_camera_sensor_db();
        let image_override = CameraMetadataOverrideV1 {
            camera_make: Some("Custom".to_string()),
            camera_model: Some("ProtoCam".to_string()),
            lens_name: None,
            sensor_width_mm: Some(44.0),
            sensor_height_mm: Some(33.0),
        };
        let resolved = resolve_image_camera_metadata(
            Some(&source_metadata()),
            None,
            Some(&image_override),
            &BTreeMap::new(),
            &db,
            CameraDbModelOnlyFallbackPolicy::Deny,
        )
        .unwrap()
        .unwrap();
        assert_eq!(resolved.make_name.as_deref(), Some("Custom"));
        assert_eq!(resolved.model_name.as_deref(), Some("ProtoCam"));
        assert_eq!(
            resolved.provenance.make_name,
            aurastitch_core::exif::MetadataValueSource::Override
        );
        assert_eq!(resolved.sensor_width_mm, Some(44.0));
        assert_eq!(
            resolved.provenance.sensor_width_mm,
            aurastitch_core::exif::MetadataValueSource::Override
        );
    }

    #[test]
    fn resolve_project_camera_metadata_does_not_change_existing_project_without_reapply() {
        let db = seed_camera_sensor_db();
        let mut project = crate::AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![crate::ProjectImageV1 {
                id: 0,
                image: crate::ImageRef {
                    path: "a.jpg".into(),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,
                source_metadata: Some(source_metadata()),
                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
                unplaced: None,
            }],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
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
            photometric: crate::PhotometricSettingsV1::default(),
            output: crate::OutputSettingsV1::default(),
            color_management: crate::ColorManagementSettingsV1::default(),
            metadata: crate::ProjectMetadataV1::default(),
            metadata_placement: crate::MetadataPlacementSettingsV1::default(),
            editor: Default::default(),
            parallax: Default::default(),
            editor_ui: crate::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        resolve_project_camera_metadata(
            &mut project,
            &db,
            None,
            CameraDbModelOnlyFallbackPolicy::Deny,
        )
        .unwrap();
        let first = project.images[0].exif.clone().unwrap();

        let mut changed_db = db.clone();
        changed_db.entries[2].sensor_width_mm = 50.0;
        changed_db.entries[2].sensor_height_mm = 40.0;

        let loaded = project.images[0].exif.clone().unwrap();
        assert_eq!(loaded.sensor_width_mm, first.sensor_width_mm);
        assert_eq!(loaded.sensor_height_mm, first.sensor_height_mm);

        resolve_project_camera_metadata(
            &mut project,
            &changed_db,
            None,
            CameraDbModelOnlyFallbackPolicy::Deny,
        )
        .unwrap();
        let reapplied = project.images[0].exif.clone().unwrap();
        assert_eq!(reapplied.sensor_width_mm, Some(50.0));
        assert_eq!(reapplied.sensor_height_mm, Some(40.0));
    }

    #[test]
    fn camera_db_loads_and_migrates_v0() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("camera-db-v0.json");
        std::fs::write(
            &path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "version": 0,
                "entries": [
                    {
                        "stable_id": "sony-ilce-7rm5",
                        "make": "Sony Corporation",
                        "model": "ILCE-7RM5",
                        "sensor_width_mm": 35.7,
                        "sensor_height_mm": 23.8
                    }
                ]
            }))
            .unwrap(),
        )
        .unwrap();
        let db = CameraSensorDbV1::load_json(&path).unwrap();
        assert_eq!(db.version, 1);
        assert_eq!(db.entries.len(), 1);
        assert!(db.entries[0].aliases.is_empty());
        assert_eq!(db.entries[0].make, "Sony");
    }

    #[test]
    fn load_or_create_global_camera_sensor_db_bootstraps_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("nested").join("camera_sensor_db.json");
        assert!(!path.exists());
        let db = load_or_create_global_camera_sensor_db(Some(&path)).unwrap();
        assert!(path.is_file());
        assert_eq!(db.version, 1);
        assert!(!db.entries.is_empty());
    }
}
