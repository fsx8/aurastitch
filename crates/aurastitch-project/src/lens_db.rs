use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

const DEFAULT_FOCAL_TOLERANCE_MM: f64 = 0.75;
const DEFAULT_FOCUS_TOLERANCE_M: f64 = 0.25;

/// Display placeholder for the camera model of camera-agnostic
/// ([`LensDbEntryV1::camera_model_any`]) lens DB entries.
pub const CAMERA_MODEL_ANY_PLACEHOLDER: &str = "Any";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct LensDbVariantKeyV1 {
    #[serde(default)]
    pub focal_length_mm: Option<f64>,
    #[serde(default = "default_focal_tolerance_mm")]
    pub focal_length_tolerance_mm: f64,
    #[serde(default)]
    pub orientation: Option<u8>,
    #[serde(default)]
    pub focus_distance_m: Option<f64>,
    #[serde(default = "default_focus_tolerance_m")]
    pub focus_distance_tolerance_m: f64,
}

fn default_focal_tolerance_mm() -> f64 {
    DEFAULT_FOCAL_TOLERANCE_MM
}

fn default_focus_tolerance_m() -> f64 {
    DEFAULT_FOCUS_TOLERANCE_M
}

impl LensDbVariantKeyV1 {
    pub fn validate_basic(&self, context: &str) -> anyhow::Result<()> {
        if let Some(focal) = self.focal_length_mm {
            if !(focal.is_finite() && focal > 0.0) {
                anyhow::bail!("{context}.focal_length_mm must be finite and > 0");
            }
        }
        if !(self.focal_length_tolerance_mm.is_finite() && self.focal_length_tolerance_mm >= 0.0) {
            anyhow::bail!("{context}.focal_length_tolerance_mm must be finite and >= 0");
        }
        if let Some(orientation) = self.orientation {
            if !(1..=8).contains(&orientation) {
                anyhow::bail!("{context}.orientation must be within 1..=8");
            }
        }
        if let Some(focus) = self.focus_distance_m {
            if !(focus.is_finite() && focus > 0.0) {
                anyhow::bail!("{context}.focus_distance_m must be finite and > 0");
            }
        }
        if !(self.focus_distance_tolerance_m.is_finite() && self.focus_distance_tolerance_m >= 0.0)
        {
            anyhow::bail!("{context}.focus_distance_tolerance_m must be finite and >= 0");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct LensDbQualityMetricsV1 {
    #[serde(default)]
    pub sample_count: u32,
    #[serde(default)]
    pub mean_reprojection_error_px: Option<f64>,
    #[serde(default)]
    pub confidence_score: Option<f64>,
    #[serde(default)]
    pub recommendation: Option<String>,
}

impl LensDbQualityMetricsV1 {
    pub fn validate_basic(&self, context: &str) -> anyhow::Result<()> {
        if let Some(err) = self.mean_reprojection_error_px {
            if !(err.is_finite() && err >= 0.0) {
                anyhow::bail!("{context}.mean_reprojection_error_px must be finite and >= 0");
            }
        }
        if let Some(score) = self.confidence_score {
            if !(score.is_finite() && (0.0..=1.0).contains(&score)) {
                anyhow::bail!("{context}.confidence_score must be finite and within [0,1]");
            }
        }
        Ok(())
    }

    pub fn from_calibration_analysis(
        analysis: &aurastitch_core::calibration::CalibrationAnalysis,
    ) -> Self {
        let recommendation = match analysis.recommendation.status {
            aurastitch_core::calibration::CalibrationRecommendationStatus::Pass => {
                "pass".to_string()
            }
            aurastitch_core::calibration::CalibrationRecommendationStatus::Warn => {
                "warn".to_string()
            }
            aurastitch_core::calibration::CalibrationRecommendationStatus::Fail => {
                "fail".to_string()
            }
        };
        let recommendation_weight = match analysis.recommendation.status {
            aurastitch_core::calibration::CalibrationRecommendationStatus::Pass => 1.0,
            aurastitch_core::calibration::CalibrationRecommendationStatus::Warn => 0.8,
            aurastitch_core::calibration::CalibrationRecommendationStatus::Fail => 0.45,
        };
        let error_factor = 1.0 / (1.0 + 0.5 * analysis.metrics.rms_reprojection_error_px.max(0.0));
        let coverage_factor = analysis.metrics.coverage.min.clamp(0.0, 1.0);
        let tracks_factor = ((analysis.metrics.tracks as f64) / 200.0).clamp(0.0, 1.0);
        let confidence = (recommendation_weight
            * error_factor
            * (0.5 + 0.5 * coverage_factor)
            * (0.5 + 0.5 * tracks_factor))
            .clamp(0.0, 1.0);
        Self {
            sample_count: analysis.metrics.observations,
            mean_reprojection_error_px: Some(analysis.metrics.mean_reprojection_error_px),
            confidence_score: Some(confidence),
            recommendation: Some(recommendation),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensDbVariantV1 {
    pub stable_id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub key: LensDbVariantKeyV1,
    pub kind: aurastitch_core::lens::LensModelKind,
    pub params: aurastitch_core::lens::LensParams,
    #[serde(default)]
    pub locks: aurastitch_core::lens::LensLocks,
    #[serde(default)]
    pub priors: aurastitch_core::lens::LensPriors,
    #[serde(default)]
    pub rolling_shutter: Option<aurastitch_core::lens::RollingShutterParamsV1>,
    #[serde(default)]
    pub vignetting: Option<aurastitch_core::photometric::vignetting::VignettingParams>,
    #[serde(default)]
    pub chromatic_aberration: Option<aurastitch_core::color::ChromaticAberrationParams>,
    #[serde(default)]
    pub quality: LensDbQualityMetricsV1,
    /// Source image resolution (width, height) the pixel-unit intrinsics
    /// (fx/fy/cx/cy) were calibrated at, when known. Applying a variant to
    /// images at a different resolution must rescale those intrinsics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_size: Option<(u32, u32)>,
}

impl LensDbVariantV1 {
    pub fn validate_basic(&self, context: &str) -> anyhow::Result<()> {
        if self.stable_id.trim().is_empty() {
            anyhow::bail!("{context}.stable_id must be non-empty");
        }
        self.key.validate_basic(&format!("{context}.key"))?;
        let profile = crate::lens_profiles::LensProfileV1 {
            version: 1,
            id: self.stable_id.clone(),
            name: self.label.clone().unwrap_or_else(|| self.stable_id.clone()),
            created_at: None,
            updated_at: None,
            tags: Vec::new(),
            source: crate::lens_profiles::LensProfileSourceV1::Manual,
            kind: self.kind,
            params: self.params,
            locks: self.locks,
            priors: self.priors,
            rolling_shutter: self.rolling_shutter,
            vignetting: self.vignetting,
            chromatic_aberration: self.chromatic_aberration,
        };
        profile.validate_basic()?;
        self.quality.validate_basic(&format!("{context}.quality"))?;
        Ok(())
    }

    pub fn payload_hash(&self) -> anyhow::Result<String> {
        #[derive(Serialize)]
        struct Payload<'a> {
            key: &'a LensDbVariantKeyV1,
            kind: aurastitch_core::lens::LensModelKind,
            params: &'a aurastitch_core::lens::LensParams,
            locks: &'a aurastitch_core::lens::LensLocks,
            priors: &'a aurastitch_core::lens::LensPriors,
            rolling_shutter: &'a Option<aurastitch_core::lens::RollingShutterParamsV1>,
            vignetting: &'a Option<aurastitch_core::photometric::vignetting::VignettingParams>,
            chromatic_aberration: &'a Option<aurastitch_core::color::ChromaticAberrationParams>,
            quality: &'a LensDbQualityMetricsV1,
        }
        let payload = Payload {
            key: &self.key,
            kind: self.kind,
            params: &self.params,
            locks: &self.locks,
            priors: &self.priors,
            rolling_shutter: &self.rolling_shutter,
            vignetting: &self.vignetting,
            chromatic_aberration: &self.chromatic_aberration,
            quality: &self.quality,
        };
        sha256_json(&payload).context("hash lens DB variant payload")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensDbEntryV1 {
    pub stable_id: String,
    pub display_name: String,
    #[serde(default)]
    pub camera_make: Option<String>,
    pub camera_model: String,
    #[serde(default)]
    pub camera_aliases: Vec<crate::camera_db::CameraIdentityAliasV1>,
    pub lens_model: String,
    #[serde(default)]
    pub lens_aliases: Vec<String>,
    /// Camera-agnostic entry: matching happens on lens identity alone, for
    /// every EXIF camera model. Used by the bundled factory lens entries
    /// (fisheye lenses ship in many mounts); `camera_model` then carries the
    /// display placeholder "Any". Defaults to `false`, and the field is
    /// omitted when serializing, so existing user DB files and their lookup
    /// behavior are unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub camera_model_any: bool,
    /// Provenance flag: [`crate::factory_db::FACTORY_PROVENANCE`] ("factory")
    /// for the bundled factory entries; `None` for user entries. The field is
    /// omitted when serializing user entries, so user DB files serialize
    /// exactly as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
    #[serde(default)]
    pub variants: Vec<LensDbVariantV1>,
}

impl LensDbEntryV1 {
    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.stable_id.trim().is_empty() {
            anyhow::bail!("lens DB entry stable_id must be non-empty");
        }
        if self.display_name.trim().is_empty() {
            anyhow::bail!(
                "lens DB entry '{}' display_name must be non-empty",
                self.stable_id
            );
        }
        if normalize_optional_lookup(self.camera_model.as_str()).is_none() {
            anyhow::bail!(
                "lens DB entry '{}' camera_model must be non-empty",
                self.stable_id
            );
        }
        if normalize_optional_lookup(self.lens_model.as_str()).is_none() {
            anyhow::bail!(
                "lens DB entry '{}' lens_model must be non-empty",
                self.stable_id
            );
        }
        if self.camera_model_any && self.camera_model != CAMERA_MODEL_ANY_PLACEHOLDER {
            anyhow::bail!(
                "lens DB entry '{}' with camera_model_any must set camera_model to \"{}\"",
                self.stable_id,
                CAMERA_MODEL_ANY_PLACEHOLDER
            );
        }
        if self.camera_model_any && self.camera_make.is_some() {
            anyhow::bail!(
                "lens DB entry '{}' with camera_model_any must not set camera_make",
                self.stable_id
            );
        }
        if let Some(provenance) = self.provenance.as_deref() {
            if normalize_optional_lookup(provenance).is_none() {
                anyhow::bail!(
                    "lens DB entry '{}' provenance must be non-empty",
                    self.stable_id
                );
            }
        }
        let mut variant_ids = BTreeSet::new();
        for (idx, alias) in self.camera_aliases.iter().enumerate() {
            if normalize_optional_lookup(alias.model.as_str()).is_none() {
                anyhow::bail!(
                    "lens DB entry '{}' camera_aliases[{idx}].model must be non-empty",
                    self.stable_id
                );
            }
        }
        for (idx, alias) in self.lens_aliases.iter().enumerate() {
            if normalize_optional_lookup(alias.as_str()).is_none() {
                anyhow::bail!(
                    "lens DB entry '{}' lens_aliases[{idx}] must be non-empty",
                    self.stable_id
                );
            }
        }
        for variant in &self.variants {
            variant.validate_basic(&format!(
                "entries[{}].variants[{}]",
                self.stable_id, variant.stable_id
            ))?;
            if !variant_ids.insert(variant.stable_id.clone()) {
                anyhow::bail!(
                    "lens DB entry '{}' has duplicate variant stable_id '{}'",
                    self.stable_id,
                    variant.stable_id
                );
            }
        }
        if self.variants.is_empty() {
            anyhow::bail!(
                "lens DB entry '{}' must contain at least one variant",
                self.stable_id
            );
        }
        Ok(())
    }

    pub fn payload_hash(&self) -> anyhow::Result<String> {
        let mut normalized = self.clone();
        normalize_entry(&mut normalized);
        sha256_json(&normalized).context("hash lens DB entry payload")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensDbBackupV1 {
    pub backup_id: String,
    pub entry_stable_id: String,
    pub entry_display_name: String,
    pub variant: LensDbVariantV1,
    pub variant_payload_hash: String,
    /// Entry identity captured by the delete flow so `restore_backup`
    /// can recreate an entry that was removed entirely. `None` on backups
    /// written before this field existed (replace-save flow); those restore
    /// into placeholder-identity entries preserving the variant payload.
    #[serde(default)]
    pub entry_camera_model: Option<String>,
    #[serde(default)]
    pub entry_lens_model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensDatabaseV1 {
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<LensDbEntryV1>,
    #[serde(default)]
    pub backups: Vec<LensDbBackupV1>,
}

impl LensDatabaseV1 {
    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("read lens DB {}", path.display()))?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .with_context(|| format!("parse lens DB {}", path.display()))?;
        let version = value.get("version").and_then(|v| v.as_u64()).unwrap_or(0);
        let mut db = match version {
            0 => {
                let legacy: LensDatabaseV0 = serde_json::from_value(value)
                    .with_context(|| format!("parse lens DB v0 {}", path.display()))?;
                legacy.migrate_to_v1()
            }
            1 => serde_json::from_value(value)
                .with_context(|| format!("parse lens DB v1 {}", path.display()))?,
            other => anyhow::bail!("unsupported lens DB version {other} (supports v1)"),
        };
        db.validate_basic()?;
        db.normalize_for_save();
        Ok(db)
    }

    pub fn save_json(&self, path: &Path) -> anyhow::Result<()> {
        self.validate_basic()?;
        let mut normalized = self.clone();
        normalized.normalize_for_save();
        let bytes = serde_json::to_vec_pretty(&normalized).context("serialize lens DB")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        std::fs::write(path, bytes).with_context(|| format!("write lens DB {}", path.display()))
    }

    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.version != 1 {
            anyhow::bail!("unsupported lens DB version {} (supports v1)", self.version);
        }
        let mut entry_ids = BTreeSet::new();
        let mut backup_ids = BTreeSet::new();
        for entry in &self.entries {
            entry.validate_basic()?;
            if !entry_ids.insert(entry.stable_id.clone()) {
                anyhow::bail!("duplicate lens DB stable_id '{}'", entry.stable_id);
            }
        }
        for backup in &self.backups {
            if backup.backup_id.trim().is_empty() {
                anyhow::bail!("lens DB backup_id must be non-empty");
            }
            if !backup_ids.insert(backup.backup_id.clone()) {
                anyhow::bail!("duplicate lens DB backup_id '{}'", backup.backup_id);
            }
            if backup.entry_stable_id.trim().is_empty() {
                anyhow::bail!(
                    "lens DB backup '{}' entry_stable_id must be non-empty",
                    backup.backup_id
                );
            }
            if backup.entry_display_name.trim().is_empty() {
                anyhow::bail!(
                    "lens DB backup '{}' entry_display_name must be non-empty",
                    backup.backup_id
                );
            }
            backup
                .variant
                .validate_basic(&format!("backups[{}].variant", backup.backup_id))?;
            let expected_hash = backup.variant.payload_hash()?;
            if backup.variant_payload_hash != expected_hash {
                anyhow::bail!(
                    "lens DB backup '{}' variant_payload_hash does not match variant payload",
                    backup.backup_id
                );
            }
        }
        Ok(())
    }

    pub fn normalize_for_save(&mut self) {
        for entry in &mut self.entries {
            normalize_entry(entry);
        }
        self.entries.sort_by(|a, b| a.stable_id.cmp(&b.stable_id));
        self.backups.sort_by(|a, b| a.backup_id.cmp(&b.backup_id));
    }

    pub fn entry_by_id(&self, stable_id: &str) -> Option<&LensDbEntryV1> {
        self.entries
            .iter()
            .find(|entry| entry.stable_id == stable_id)
    }

    pub fn find_variant(
        &self,
        entry_stable_id: &str,
        variant_stable_id: &str,
    ) -> Option<(&LensDbEntryV1, &LensDbVariantV1)> {
        let entry = self.entry_by_id(entry_stable_id)?;
        let variant = entry
            .variants
            .iter()
            .find(|variant| variant.stable_id == variant_stable_id)?;
        Some((entry, variant))
    }

    pub fn match_candidate_for_query(
        &self,
        entry_stable_id: &str,
        variant_stable_id: &str,
        query: &LensDbMatchQueryV1,
    ) -> anyhow::Result<Option<LensDbMatchCandidateV1>> {
        let (entry, variant) = self
            .find_variant(entry_stable_id, variant_stable_id)
            .ok_or_else(|| {
                anyhow::anyhow!("lens DB variant not found: {entry_stable_id}/{variant_stable_id}")
            })?;
        Ok(score_variant_match(
            entry,
            variant,
            &query.clone().normalized(),
        ))
    }

    pub fn auto_match(
        &self,
        query: &LensDbMatchQueryV1,
    ) -> anyhow::Result<LensDbAutoMatchOutcomeV1> {
        let normalized_query = query.clone().normalized();
        if normalized_query.camera_model.is_none()
            && normalized_query.lens_model.is_none()
            && normalized_query.focal_length_mm.is_none()
        {
            return Ok(LensDbAutoMatchOutcomeV1::NoMatch(LensDbNoMatchV1 {
                query: normalized_query,
                reason: LensDbNoMatchReasonV1::MissingExif,
                guidance: vec![
                    "No usable EXIF metadata was available for lens matching.".to_string(),
                    "Review the lens manually or add a camera/lens override before saving a match."
                        .to_string(),
                ],
            }));
        }
        let Some(_lens_model) = normalized_query.lens_model.as_ref() else {
            return Ok(LensDbAutoMatchOutcomeV1::NoMatch(LensDbNoMatchV1 {
                query: normalized_query,
                reason: LensDbNoMatchReasonV1::MissingLensModel,
                guidance: vec![
                    "Lens EXIF is missing, so the lens DB will not guess a profile.".to_string(),
                    "Pick a lens entry manually or add a lens-name override before matching."
                        .to_string(),
                ],
            }));
        };

        let mut candidates = Vec::new();
        let mut focal_blocked = false;
        let mut orientation_blocked = false;
        for entry in &self.entries {
            for variant in &entry.variants {
                match score_variant_match(entry, variant, &normalized_query) {
                    Some(candidate) => candidates.push(candidate),
                    None => {
                        if variant.key.focal_length_mm.is_some()
                            && normalized_query.focal_length_mm.is_none()
                        {
                            focal_blocked = true;
                        }
                        if variant.key.orientation.is_some()
                            && normalized_query.orientation.is_none()
                        {
                            orientation_blocked = true;
                        }
                    }
                }
            }
        }

        if candidates.is_empty() {
            let (reason, guidance) = if normalized_query.focal_length_mm.is_none() && focal_blocked
            {
                (
                    LensDbNoMatchReasonV1::MissingFocalLength,
                    vec![
                        "The lens DB has focal-length variants, but the image metadata does not include focal length."
                            .to_string(),
                        "Review the lens manually or supply a focal-length override before matching."
                            .to_string(),
                    ],
                )
            } else if normalized_query.orientation.is_none() && orientation_blocked {
                (
                    LensDbNoMatchReasonV1::MissingOrientation,
                    vec![
                        "The candidate lens entries require orientation-specific variants, but the image metadata does not include orientation."
                            .to_string(),
                        "Review the lens manually or normalize orientation metadata before matching."
                            .to_string(),
                    ],
                )
            } else {
                (
                    LensDbNoMatchReasonV1::NoCompatibleEntries,
                    vec![
                        "No compatible lens DB entry matched the camera/lens metadata conservatively."
                            .to_string(),
                        "Pick a lens entry manually or save this optimized lens group as a new DB entry."
                            .to_string(),
                    ],
                )
            };
            return Ok(LensDbAutoMatchOutcomeV1::NoMatch(LensDbNoMatchV1 {
                query: normalized_query,
                reason,
                guidance,
            }));
        }

        candidates.sort_by(|a, b| {
            b.score
                .total_score
                .cmp(&a.score.total_score)
                .then_with(|| a.entry_stable_id.cmp(&b.entry_stable_id))
                .then_with(|| a.variant_stable_id.cmp(&b.variant_stable_id))
        });
        if candidates.len() > 1
            && candidates[0].score.total_score == candidates[1].score.total_score
        {
            return Ok(LensDbAutoMatchOutcomeV1::Ambiguous(LensDbAmbiguousMatchV1 {
                query: normalized_query,
                candidates,
                guidance: vec![
                    "Multiple lens DB variants matched equally well, so AuraStitch did not auto-apply one."
                        .to_string(),
                    "Choose one explicitly to keep project results deterministic.".to_string(),
                ],
            }));
        }

        let best = candidates[0].clone();
        Ok(LensDbAutoMatchOutcomeV1::Matched(LensDbResolvedMatchV1 {
            candidate: best,
            alternatives: candidates.into_iter().skip(1).collect(),
        }))
    }

    pub fn prepare_save_from_lens_group(
        &self,
        group: &aurastitch_core::lens::LensGroup,
        target: LensDbSaveTargetV1,
        variant_key: LensDbVariantKeyV1,
        quality: LensDbQualityMetricsV1,
        compatibility_corpus: &[LensDbCorpusItemV1],
        image_size: Option<(u32, u32)>,
    ) -> anyhow::Result<LensDbSavePreviewV1> {
        variant_key.validate_basic("variant_key")?;
        quality.validate_basic("quality")?;
        let after_variant = make_variant_from_lens_group(
            group,
            target.variant_stable_id().to_string(),
            variant_key,
            quality.clone(),
            image_size,
        );
        let mut before_variant = None;
        let mut before_hash = None;
        let mut backup_id = None;
        let compatibility_entry = match &target {
            LensDbSaveTargetV1::ReplaceVariant {
                entry_stable_id,
                variant_stable_id,
            } => {
                let (entry, variant) = self
                    .find_variant(entry_stable_id, variant_stable_id)
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "lens DB variant not found: {entry_stable_id}/{variant_stable_id}"
                        )
                    })?;
                before_hash = Some(variant.payload_hash()?);
                backup_id = before_hash.as_ref().map(|hash| {
                    make_backup_id(entry.stable_id.as_str(), variant.stable_id.as_str(), hash)
                });
                before_variant = Some(variant.clone());
                entry.clone()
            }
            LensDbSaveTargetV1::CreateVariant {
                entry_stable_id, ..
            } => {
                let Some(entry) = self.entry_by_id(entry_stable_id) else {
                    anyhow::bail!("lens DB entry not found: {entry_stable_id}");
                };
                entry.clone()
            }
            LensDbSaveTargetV1::CreateEntry {
                entry_stable_id,
                display_name,
                camera_make,
                camera_model,
                lens_model,
                lens_aliases,
                ..
            } => {
                if self.entry_by_id(entry_stable_id).is_some() {
                    anyhow::bail!("lens DB entry already exists: {entry_stable_id}");
                }
                let entry = LensDbEntryV1 {
                    stable_id: entry_stable_id.clone(),
                    display_name: display_name.clone(),
                    camera_make: camera_make.clone(),
                    camera_model: camera_model.clone(),
                    camera_aliases: Vec::new(),
                    lens_model: lens_model.clone(),
                    lens_aliases: lens_aliases.clone(),
                    camera_model_any: false,
                    provenance: None,
                    variants: vec![after_variant.clone()],
                };
                entry.validate_basic()?;
                entry
            }
        };
        let diffs = json_field_diffs(
            before_variant
                .as_ref()
                .and_then(|variant| serde_json::to_value(variant).ok()),
            serde_json::to_value(&after_variant).ok(),
            "variant",
        );
        let compatibility = compute_compatibility_summary(
            &compatibility_entry,
            &after_variant,
            compatibility_corpus,
        )?;
        Ok(LensDbSavePreviewV1 {
            target,
            before_variant: before_variant.clone(),
            after_variant,
            diffs,
            before_quality: before_variant
                .as_ref()
                .map(|variant| variant.quality.clone()),
            after_quality: quality,
            compatibility,
            will_create_backup: before_variant.is_some(),
            backup_id,
            replaced_variant_payload_hash: before_hash,
        })
    }

    pub fn commit_save_preview(
        &mut self,
        preview: &LensDbSavePreviewV1,
        confirmed: bool,
    ) -> anyhow::Result<()> {
        if !confirmed {
            anyhow::bail!("lens DB save requires explicit confirmation");
        }
        preview
            .after_variant
            .validate_basic("save_preview.after_variant")?;
        match &preview.target {
            LensDbSaveTargetV1::ReplaceVariant {
                entry_stable_id,
                variant_stable_id,
            } => {
                let entry = self
                    .entries
                    .iter_mut()
                    .find(|entry| entry.stable_id == *entry_stable_id)
                    .ok_or_else(|| anyhow::anyhow!("lens DB entry not found: {entry_stable_id}"))?;
                let idx = entry
                    .variants
                    .iter()
                    .position(|variant| variant.stable_id == *variant_stable_id)
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "lens DB variant not found: {entry_stable_id}/{variant_stable_id}"
                        )
                    })?;
                let current_hash = entry.variants[idx].payload_hash()?;
                if preview.replaced_variant_payload_hash.as_deref() != Some(current_hash.as_str()) {
                    anyhow::bail!(
                        "lens DB save preview is stale for {entry_stable_id}/{variant_stable_id}; rebuild the diff preview before saving"
                    );
                }
                if let Some(backup_id) = preview.backup_id.as_ref() {
                    if !self
                        .backups
                        .iter()
                        .any(|backup| backup.backup_id == *backup_id)
                    {
                        self.backups.push(LensDbBackupV1 {
                            backup_id: backup_id.clone(),
                            entry_stable_id: entry_stable_id.clone(),
                            entry_display_name: entry.display_name.clone(),
                            variant: entry.variants[idx].clone(),
                            variant_payload_hash: current_hash,
                            entry_camera_model: Some(entry.camera_model.clone()),
                            entry_lens_model: Some(entry.lens_model.clone()),
                        });
                    }
                }
                entry.variants[idx] = preview.after_variant.clone();
            }
            LensDbSaveTargetV1::CreateVariant {
                entry_stable_id,
                variant_stable_id,
            } => {
                let entry = self
                    .entries
                    .iter_mut()
                    .find(|entry| entry.stable_id == *entry_stable_id)
                    .ok_or_else(|| anyhow::anyhow!("lens DB entry not found: {entry_stable_id}"))?;
                if entry
                    .variants
                    .iter()
                    .any(|variant| variant.stable_id == *variant_stable_id)
                {
                    anyhow::bail!(
                        "lens DB variant already exists: {entry_stable_id}/{variant_stable_id}"
                    );
                }
                entry.variants.push(preview.after_variant.clone());
            }
            LensDbSaveTargetV1::CreateEntry {
                entry_stable_id,
                display_name,
                camera_make,
                camera_model,
                lens_model,
                lens_aliases,
                ..
            } => {
                if self.entry_by_id(entry_stable_id).is_some() {
                    anyhow::bail!("lens DB entry already exists: {entry_stable_id}");
                }
                self.entries.push(LensDbEntryV1 {
                    stable_id: entry_stable_id.clone(),
                    display_name: display_name.clone(),
                    camera_make: camera_make.clone(),
                    camera_model: camera_model.clone(),
                    camera_aliases: Vec::new(),
                    lens_model: lens_model.clone(),
                    lens_aliases: lens_aliases.clone(),
                    camera_model_any: false,
                    provenance: None,
                    variants: vec![preview.after_variant.clone()],
                });
            }
        }
        self.validate_basic()?;
        self.normalize_for_save();
        Ok(())
    }

    pub fn restore_backup(&mut self, backup_id: &str) -> anyhow::Result<()> {
        let backup = self
            .backups
            .iter()
            .find(|backup| backup.backup_id == backup_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("lens DB backup not found: {backup_id}"))?;
        let Some(entry_idx) = self
            .entries
            .iter()
            .position(|entry| entry.stable_id == backup.entry_stable_id)
        else {
            // delete flow: the whole entry is gone. Recreate it from
            // the backup — identity strings when the backup captured them,
            // placeholder identity for legacy backups (documented limitation;
            // the calibrated variant payload is what matters). The restored
            // entry carries exactly the backed-up variant.
            let entry = LensDbEntryV1 {
                stable_id: backup.entry_stable_id.clone(),
                display_name: backup.entry_display_name.clone(),
                camera_make: None,
                camera_model: backup
                    .entry_camera_model
                    .clone()
                    .unwrap_or_else(|| "Unknown camera".to_string()),
                camera_aliases: Vec::new(),
                lens_model: backup
                    .entry_lens_model
                    .clone()
                    .unwrap_or_else(|| "Unknown lens".to_string()),
                lens_aliases: Vec::new(),
                camera_model_any: false,
                provenance: None,
                variants: vec![backup.variant.clone()],
            };
            self.entries.push(entry);
            self.validate_basic()?;
            self.normalize_for_save();
            return Ok(());
        };
        let entry = &mut self.entries[entry_idx];
        if let Some(idx) = entry
            .variants
            .iter()
            .position(|variant| variant.stable_id == backup.variant.stable_id)
        {
            entry.variants[idx] = backup.variant;
        } else {
            entry.variants.push(backup.variant);
        }
        self.validate_basic()?;
        self.normalize_for_save();
        Ok(())
    }

    /// Delete a whole lens DB entry. Every variant is
    /// backed up first (one [`LensDbBackupV1`] record per variant, mirroring
    /// the `commit_save_preview` replace discipline) so `restore_backup` can
    /// resurrect the data. `confirmed` must be true — same explicit
    /// confirmation gate as `commit_save_preview`.
    pub fn delete_entry(&mut self, entry_stable_id: &str, confirmed: bool) -> anyhow::Result<()> {
        if !confirmed {
            anyhow::bail!("lens DB delete requires explicit confirmation");
        }
        let idx = self
            .entries
            .iter()
            .position(|entry| entry.stable_id == entry_stable_id)
            .ok_or_else(|| anyhow::anyhow!("lens DB entry not found: {entry_stable_id}"))?;
        let entry = self.entries.remove(idx);
        let existing: BTreeSet<String> = self.backups.iter().map(|b| b.backup_id.clone()).collect();
        let mut next_suffix = 0u32;
        for variant in &entry.variants {
            // Backup ids must be unique across the store; reuse the replace
            // flow's shape (`delete-...`) with a numeric suffix when needed.
            let mut backup_id = format!("delete-{}", variant.stable_id);
            while existing.contains(&backup_id) {
                next_suffix += 1;
                backup_id = format!("delete-{}-{next_suffix}", variant.stable_id);
            }
            let variant_payload_hash = variant.payload_hash()?;
            if !self.backups.iter().any(|b| {
                b.entry_stable_id == entry.stable_id
                    && b.variant.stable_id == variant.stable_id
                    && b.variant_payload_hash == variant_payload_hash
            }) {
                self.backups.push(LensDbBackupV1 {
                    backup_id,
                    entry_stable_id: entry.stable_id.clone(),
                    entry_display_name: entry.display_name.clone(),
                    variant: variant.clone(),
                    variant_payload_hash,
                    entry_camera_model: Some(entry.camera_model.clone()),
                    entry_lens_model: Some(entry.lens_model.clone()),
                });
            }
        }
        self.validate_basic()?;
        self.normalize_for_save();
        Ok(())
    }

    /// Append a fresh placeholder entry (the Lens Database dialog's
    /// "+" action). The entry carries one default Rectilinear
    /// variant so the store's at-least-one-variant invariant holds; callers
    /// refine it through the calibration/save flows.
    pub fn add_placeholder_entry(&mut self) -> anyhow::Result<String> {
        let mut suffix = 1u32;
        let stable_id = loop {
            let candidate = format!("new-lens-{suffix}");
            if self.entry_by_id(&candidate).is_none() {
                break candidate;
            }
            suffix += 1;
        };
        let variant_stable_id = "default";
        let entry = LensDbEntryV1 {
            stable_id: stable_id.clone(),
            display_name: format!("New lens {suffix}"),
            camera_make: None,
            camera_model: "Unknown camera".to_string(),
            camera_aliases: Vec::new(),
            lens_model: "Unknown lens".to_string(),
            lens_aliases: Vec::new(),
            camera_model_any: false,
            provenance: None,
            variants: vec![LensDbVariantV1 {
                stable_id: variant_stable_id.to_string(),
                label: None,
                key: LensDbVariantKeyV1::default(),
                kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
                params: aurastitch_core::lens::LensParams::from_image_size_default(4000, 3000),
                locks: aurastitch_core::lens::LensLocks::default(),
                priors: aurastitch_core::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
                quality: LensDbQualityMetricsV1::default(),
                image_size: None,
            }],
        };
        entry.validate_basic()?;
        self.entries.push(entry);
        self.validate_basic()?;
        self.normalize_for_save();
        Ok(stable_id)
    }
}

pub fn load_or_create_global_lens_db(
    path_override: Option<&Path>,
) -> anyhow::Result<LensDatabaseV1> {
    let path = match path_override {
        Some(path) => path.to_path_buf(),
        None => crate::global_db::default_lens_db_path()?,
    };
    if path.is_file() {
        return LensDatabaseV1::load_json(&path);
    }
    crate::global_db::ensure_parent_dir(&path)?;
    let db = LensDatabaseV1 {
        version: 1,
        entries: Vec::new(),
        backups: Vec::new(),
    };
    db.save_json(&path)?;
    Ok(db)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct LensDbMatchQueryV1 {
    #[serde(default)]
    pub camera_make: Option<String>,
    #[serde(default)]
    pub camera_model: Option<String>,
    #[serde(default)]
    pub lens_model: Option<String>,
    #[serde(default)]
    pub focal_length_mm: Option<f64>,
    #[serde(default)]
    pub orientation: Option<u8>,
    #[serde(default)]
    pub focus_distance_m: Option<f64>,
}

impl LensDbMatchQueryV1 {
    pub fn from_exif(exif: &aurastitch_core::exif::ExifSummary) -> Self {
        Self {
            camera_make: exif.make_name.clone(),
            camera_model: exif.model_name.clone(),
            lens_model: exif.lens_model.clone(),
            focal_length_mm: exif.focal_length_mm,
            orientation: exif.orientation,
            focus_distance_m: None,
        }
        .normalized()
    }

    pub fn normalized(mut self) -> Self {
        self.camera_make = self
            .camera_make
            .map(aurastitch_core::exif::normalize_camera_make);
        self.camera_model = self
            .camera_model
            .map(aurastitch_core::exif::normalize_camera_model);
        self.lens_model = self
            .lens_model
            .map(aurastitch_core::exif::normalize_lens_model);
        self.focal_length_mm = self
            .focal_length_mm
            .filter(|value| value.is_finite() && *value > 0.0);
        self.focus_distance_m = self
            .focus_distance_m
            .filter(|value| value.is_finite() && *value > 0.0);
        self.orientation = self.orientation.filter(|value| (1..=8).contains(value));
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LensDbNoMatchReasonV1 {
    MissingExif,
    MissingLensModel,
    MissingFocalLength,
    MissingOrientation,
    NoCompatibleEntries,
    Ambiguous,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct LensDbMatchScoreV1 {
    pub total_score: i32,
    pub camera_score: i32,
    pub lens_score: i32,
    pub focal_length_score: i32,
    pub orientation_score: i32,
    pub focus_score: i32,
    #[serde(default)]
    pub focal_length_delta_mm: Option<f64>,
    #[serde(default)]
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensDbMatchCandidateV1 {
    pub entry_stable_id: String,
    pub variant_stable_id: String,
    pub entry_payload_hash: String,
    pub variant_payload_hash: String,
    pub score: LensDbMatchScoreV1,
    pub query: LensDbMatchQueryV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensDbResolvedMatchV1 {
    pub candidate: LensDbMatchCandidateV1,
    #[serde(default)]
    pub alternatives: Vec<LensDbMatchCandidateV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensDbAmbiguousMatchV1 {
    pub query: LensDbMatchQueryV1,
    pub candidates: Vec<LensDbMatchCandidateV1>,
    #[serde(default)]
    pub guidance: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensDbNoMatchV1 {
    pub query: LensDbMatchQueryV1,
    pub reason: LensDbNoMatchReasonV1,
    #[serde(default)]
    pub guidance: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LensDbAutoMatchOutcomeV1 {
    Matched(LensDbResolvedMatchV1),
    Ambiguous(LensDbAmbiguousMatchV1),
    NoMatch(LensDbNoMatchV1),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensDbCorpusItemV1 {
    pub project_id: String,
    pub lens_group_id: String,
    #[serde(default)]
    pub image_ids: Vec<u32>,
    pub query: LensDbMatchQueryV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct LensDbCompatibilitySummaryV1 {
    #[serde(default)]
    pub matching_project_ids: Vec<String>,
    #[serde(default)]
    pub matching_lens_group_ids: Vec<String>,
    #[serde(default)]
    pub matching_image_ids: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensDbFieldDiffV1 {
    pub field_path: String,
    #[serde(default)]
    pub before: Option<serde_json::Value>,
    #[serde(default)]
    pub after: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum LensDbSaveTargetV1 {
    ReplaceVariant {
        entry_stable_id: String,
        variant_stable_id: String,
    },
    CreateVariant {
        entry_stable_id: String,
        variant_stable_id: String,
    },
    CreateEntry {
        entry_stable_id: String,
        display_name: String,
        #[serde(default)]
        camera_make: Option<String>,
        camera_model: String,
        lens_model: String,
        #[serde(default)]
        lens_aliases: Vec<String>,
        variant_stable_id: String,
    },
}

impl LensDbSaveTargetV1 {
    pub fn variant_stable_id(&self) -> &str {
        match self {
            Self::ReplaceVariant {
                variant_stable_id, ..
            }
            | Self::CreateVariant {
                variant_stable_id, ..
            }
            | Self::CreateEntry {
                variant_stable_id, ..
            } => variant_stable_id.as_str(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LensDbSavePreviewV1 {
    pub target: LensDbSaveTargetV1,
    #[serde(default)]
    pub before_variant: Option<LensDbVariantV1>,
    pub after_variant: LensDbVariantV1,
    #[serde(default)]
    pub diffs: Vec<LensDbFieldDiffV1>,
    #[serde(default)]
    pub before_quality: Option<LensDbQualityMetricsV1>,
    pub after_quality: LensDbQualityMetricsV1,
    pub compatibility: LensDbCompatibilitySummaryV1,
    pub will_create_backup: bool,
    #[serde(default)]
    pub backup_id: Option<String>,
    #[serde(default)]
    pub replaced_variant_payload_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LensDbProjectDecisionV1 {
    Matched(LensDbResolvedMatchV1),
    NoMatch(LensDbNoMatchV1),
}

impl LensDbProjectDecisionV1 {
    pub fn validate_basic(&self, context: &str) -> anyhow::Result<()> {
        match self {
            Self::Matched(resolved) => {
                if resolved.candidate.entry_stable_id.trim().is_empty() {
                    anyhow::bail!("{context}.candidate.entry_stable_id must be non-empty");
                }
                if resolved.candidate.variant_stable_id.trim().is_empty() {
                    anyhow::bail!("{context}.candidate.variant_stable_id must be non-empty");
                }
                if resolved.candidate.entry_payload_hash.trim().is_empty() {
                    anyhow::bail!("{context}.candidate.entry_payload_hash must be non-empty");
                }
                if resolved.candidate.variant_payload_hash.trim().is_empty() {
                    anyhow::bail!("{context}.candidate.variant_payload_hash must be non-empty");
                }
            }
            Self::NoMatch(no_match) => {
                if matches!(no_match.reason, LensDbNoMatchReasonV1::Ambiguous)
                    && no_match.guidance.is_empty()
                {
                    anyhow::bail!(
                        "{context}.guidance must explain the ambiguous no-match decision"
                    );
                }
            }
        }
        Ok(())
    }
}

pub fn apply_variant_to_lens_group(
    group: &mut aurastitch_core::lens::LensGroup,
    variant: &LensDbVariantV1,
    target_image_size: Option<(u32, u32)>,
) {
    group.kind = variant.kind;
    let mut params = variant.params;
    match (variant.image_size, target_image_size) {
        (Some((cw, ch)), Some((tw, th)))
            if cw > 0 && ch > 0 && tw > 0 && th > 0 && (cw != tw || ch != th) =>
        {
            // Pixel-unit intrinsics scale linearly with the image geometry;
            // distortion coefficients are normalized and need no rescaling.
            let sx = tw as f64 / cw as f64;
            let sy = th as f64 / ch as f64;
            params.fx *= sx;
            params.fy *= sy;
            params.cx *= sx;
            params.cy *= sy;
        }
        (None, Some(_)) => {
            tracing::warn!(
                variant = %variant.stable_id,
                "lens DB variant records no calibration image_size; \
                 applying pixel intrinsics without rescaling"
            );
        }
        _ => {}
    }
    // The variant-level `kind` is the schema authority; keep the runtime
    // `params.kind` (what the solver/render boundary dispatches on) in sync
    // so hand-edited DB JSON cannot desynchronize the two.
    params.kind = variant.kind;
    group.params = params;
    group.locks = variant.locks;
    group.priors = variant.priors;
    group.rolling_shutter = variant.rolling_shutter;
    group.vignetting = variant.vignetting;
    group.chromatic_aberration = variant.chromatic_aberration;
}

pub fn make_variant_from_lens_group(
    group: &aurastitch_core::lens::LensGroup,
    stable_id: String,
    key: LensDbVariantKeyV1,
    quality: LensDbQualityMetricsV1,
    image_size: Option<(u32, u32)>,
) -> LensDbVariantV1 {
    let mut params = group.params;
    // Schema authority mirror of `apply_variant_to_lens_group`.
    params.kind = group.kind;
    LensDbVariantV1 {
        stable_id,
        label: None,
        key,
        kind: group.kind,
        params,
        locks: group.locks,
        priors: group.priors,
        rolling_shutter: group.rolling_shutter,
        vignetting: group.vignetting,
        chromatic_aberration: group.chromatic_aberration,
        quality,
        image_size,
    }
}

/// Lens-model change policy shared by the CLI flags and the desktop Lens
/// Settings dropdown (changing the lens type
/// invalidates the model-specific calibration).
///
/// - Setting `LensModelKind::FisheyeEquidistant` stores the image-circle
///   params on the group and re-derives `fx = fy = f_eq` from the published
///   FOV spanning the image circle at `image_size` (circular = inscribed
///   circle, full-frame = sensor diagonal). `cx`/`cy` (pixel-space shift)
///   survive; the radtan-calibrated `k1..k3`/`p1..p2` act on a different
///   radius domain in fisheye mode, so a model SWITCH resets them to zero
///   (a fresh calibration basis).
/// - Switching back to `LensModelKind::PinholeRadtan` re-seeds the heuristic
///   pinhole focal for `image_size` and resets `k1..k3`/`p1..p2` for the
///   same reason; the fisheye `f_eq` is meaningless as a pinhole focal.
/// - Re-deriving the focal requires `image_size`; without it the existing
///   `fx`/`fy` are kept (and the caller is expected to probe the size first,
///   see [`probe_group_image_size`]).
pub fn set_lens_group_model(
    group: &mut aurastitch_core::lens::LensGroup,
    kind: aurastitch_core::lens::LensModelKind,
    fisheye: aurastitch_core::lens::FisheyeCircleParams,
    image_size: Option<(u32, u32)>,
) {
    let switching_model = group.kind != kind;
    group.kind = kind;
    group.params.kind = kind;
    group.params.fisheye = fisheye;
    if switching_model {
        group.params.k1 = 0.0;
        group.params.k2 = 0.0;
        group.params.k3 = 0.0;
        group.params.p1 = 0.0;
        group.params.p2 = 0.0;
    }
    match (kind, image_size) {
        (aurastitch_core::lens::LensModelKind::FisheyeEquidistant, Some((w, h)))
            if w > 0 && h > 0 =>
        {
            // focal_px honors a non-default fisheye_factor morph; the
            // equidistant fallback only triggers for params that fail
            // FisheyeCircleParams::validate (beyond-asymptote factor/FOV).
            let f = fisheye
                .focal_px(w, h)
                .unwrap_or_else(|| fisheye.equidistant_focal_px(w, h));
            group.params.fx = f;
            group.params.fy = f;
        }
        (aurastitch_core::lens::LensModelKind::PinholeRadtan, Some((w, h)))
            if w > 0 && h > 0 && switching_model =>
        {
            let f = (w.max(h) as f64).max(1.0) * 0.8;
            group.params.fx = f;
            group.params.fy = f;
        }
        _ => {}
    }
}

/// Header-probe the pixel dimensions of the first image in `lens_group_id`.
///
/// Used to record/verify the calibration resolution of lens DB variants
/// without decoding full images.
pub fn probe_group_image_size(
    project_dir: &Path,
    project: &crate::AuraProjectV1,
    lens_group_id: &str,
) -> Option<(u32, u32)> {
    let member = project
        .images
        .iter()
        .find(|img| img.lens_group_id.as_deref() == Some(lens_group_id))?;
    let abs = project_dir.join(&member.image.path);
    let abs = if abs.is_absolute() {
        abs
    } else {
        project_dir.join(abs)
    };
    aurastitch_core::input::load_image_dimensions(&abs).ok()
}

fn normalize_entry(entry: &mut LensDbEntryV1) {
    entry.display_name = aurastitch_core::exif::normalize_optional_string(&entry.display_name)
        .unwrap_or_else(|| entry.display_name.clone());
    entry.camera_make = entry
        .camera_make
        .clone()
        .and_then(|value| normalize_optional_lookup(&value))
        .map(aurastitch_core::exif::normalize_camera_make);
    entry.camera_model = aurastitch_core::exif::normalize_camera_model(entry.camera_model.clone());
    entry.camera_aliases.sort();
    for alias in &mut entry.camera_aliases {
        alias.make = alias
            .make
            .clone()
            .and_then(|value| normalize_optional_lookup(&value))
            .map(aurastitch_core::exif::normalize_camera_make);
        alias.model = aurastitch_core::exif::normalize_camera_model(alias.model.clone());
    }
    for alias in &mut entry.lens_aliases {
        *alias = aurastitch_core::exif::normalize_lens_model(alias.clone());
    }
    entry.lens_aliases.sort();
    entry.lens_aliases.dedup();
    entry.lens_model = aurastitch_core::exif::normalize_lens_model(entry.lens_model.clone());
    entry.variants.sort_by(|a, b| a.stable_id.cmp(&b.stable_id));
    for variant in &mut entry.variants {
        normalize_variant(variant);
    }
}

fn normalize_variant(variant: &mut LensDbVariantV1) {
    variant.label = variant
        .label
        .clone()
        .and_then(|value| aurastitch_core::exif::normalize_optional_string(&value));
}

fn normalize_optional_lookup(value: &str) -> Option<String> {
    aurastitch_core::exif::normalize_optional_string(value)
}

fn score_variant_match(
    entry: &LensDbEntryV1,
    variant: &LensDbVariantV1,
    query: &LensDbMatchQueryV1,
) -> Option<LensDbMatchCandidateV1> {
    let lens_model = query.lens_model.as_ref()?;
    let mut score = LensDbMatchScoreV1::default();

    let normalized_lens = aurastitch_core::exif::normalize_lens_model(entry.lens_model.clone());
    if &normalized_lens == lens_model {
        score.lens_score = 200;
        score.reasons.push("exact lens model".to_string());
    } else if entry
        .lens_aliases
        .iter()
        .map(|alias| aurastitch_core::exif::normalize_lens_model(alias.clone()))
        .any(|alias| alias == *lens_model)
    {
        score.lens_score = 180;
        score.reasons.push("lens alias".to_string());
    } else {
        return None;
    }

    if let Some(query_model) = query.camera_model.as_ref() {
        if entry.camera_model_any {
            // Camera-agnostic entry: matches on lens identity alone and
            // contributes no camera score, so a camera-specific entry always
            // outranks it for the same lens.
            score.reasons.push("camera-agnostic entry".to_string());
        } else if entry.camera_model == *query_model
            && query
                .camera_make
                .as_ref()
                .is_none_or(|make| entry.camera_make.as_ref() == Some(make))
        {
            score.camera_score = if query.camera_make.is_some() { 100 } else { 80 };
            score.reasons.push("exact camera".to_string());
        } else {
            let alias_matches = entry.camera_aliases.iter().any(|alias| {
                alias.model == *query_model
                    && query
                        .camera_make
                        .as_ref()
                        .is_none_or(|make| alias.make.as_ref() == Some(make))
            });
            if alias_matches {
                score.camera_score = if query.camera_make.is_some() { 70 } else { 60 };
                score.reasons.push("camera alias".to_string());
            } else {
                return None;
            }
        }
    }

    if let Some(focal) = variant.key.focal_length_mm {
        let query_focal = query.focal_length_mm?;
        let delta = (query_focal - focal).abs();
        if delta > variant.key.focal_length_tolerance_mm {
            return None;
        }
        score.focal_length_delta_mm = Some(delta);
        score.focal_length_score = (50 - (delta * 10.0).round() as i32).max(1);
        score.reasons.push(format!("focal delta {:.3}mm", delta));
    }

    if let Some(orientation) = variant.key.orientation {
        if query.orientation != Some(orientation) {
            return None;
        }
        score.orientation_score = 20;
        score.reasons.push(format!("orientation {}", orientation));
    }

    if let Some(focus) = variant.key.focus_distance_m {
        let query_focus = query.focus_distance_m?;
        let delta = (query_focus - focus).abs();
        if delta > variant.key.focus_distance_tolerance_m {
            return None;
        }
        score.focus_score = (15 - (delta * 10.0).round() as i32).max(1);
        score.reasons.push(format!("focus delta {:.3}m", delta));
    }

    score.total_score = score.camera_score
        + score.lens_score
        + score.focal_length_score
        + score.orientation_score
        + score.focus_score;

    Some(LensDbMatchCandidateV1 {
        entry_stable_id: entry.stable_id.clone(),
        variant_stable_id: variant.stable_id.clone(),
        entry_payload_hash: entry.payload_hash().ok()?,
        variant_payload_hash: variant.payload_hash().ok()?,
        score,
        query: query.clone(),
    })
}

fn compute_compatibility_summary(
    entry: &LensDbEntryV1,
    variant: &LensDbVariantV1,
    compatibility_corpus: &[LensDbCorpusItemV1],
) -> anyhow::Result<LensDbCompatibilitySummaryV1> {
    let mut project_ids = BTreeSet::new();
    let mut lens_group_ids = BTreeSet::new();
    let mut image_ids = BTreeSet::new();
    for item in compatibility_corpus {
        if score_variant_match(entry, variant, &item.query.clone().normalized()).is_some() {
            project_ids.insert(item.project_id.clone());
            lens_group_ids.insert(item.lens_group_id.clone());
            for &image_id in &item.image_ids {
                image_ids.insert(image_id);
            }
        }
    }
    Ok(LensDbCompatibilitySummaryV1 {
        matching_project_ids: project_ids.into_iter().collect(),
        matching_lens_group_ids: lens_group_ids.into_iter().collect(),
        matching_image_ids: image_ids.into_iter().collect(),
    })
}

fn json_field_diffs(
    before: Option<serde_json::Value>,
    after: Option<serde_json::Value>,
    root: &str,
) -> Vec<LensDbFieldDiffV1> {
    let mut diffs = Vec::new();
    diff_json_recursive(root, before.as_ref(), after.as_ref(), &mut diffs);
    diffs.sort_by(|a, b| a.field_path.cmp(&b.field_path));
    diffs
}

fn diff_json_recursive(
    path: &str,
    before: Option<&serde_json::Value>,
    after: Option<&serde_json::Value>,
    diffs: &mut Vec<LensDbFieldDiffV1>,
) {
    if before == after {
        return;
    }
    match (before, after) {
        (
            Some(serde_json::Value::Object(before_map)),
            Some(serde_json::Value::Object(after_map)),
        ) => {
            let keys: BTreeSet<_> = before_map.keys().chain(after_map.keys()).cloned().collect();
            for key in keys {
                let next_path = format!("{path}.{key}");
                diff_json_recursive(&next_path, before_map.get(&key), after_map.get(&key), diffs);
            }
        }
        _ => diffs.push(LensDbFieldDiffV1 {
            field_path: path.to_string(),
            before: before.cloned(),
            after: after.cloned(),
        }),
    }
}

fn make_backup_id(entry_stable_id: &str, variant_stable_id: &str, payload_hash: &str) -> String {
    format!("backup::{entry_stable_id}::{variant_stable_id}::{payload_hash}")
}

fn sha256_json<T: Serialize>(value: &T) -> anyhow::Result<String> {
    let bytes = serde_json::to_vec(value)?;
    let mut hasher = sha2::Sha256::new();
    hasher.update(&bytes);
    Ok(hex::encode(hasher.finalize()))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct LensDatabaseV0 {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: Vec<LensDbEntryV0>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct LensDbEntryV0 {
    stable_id: String,
    display_name: String,
    #[serde(default)]
    camera_make: Option<String>,
    camera_model: String,
    lens_model: String,
    kind: aurastitch_core::lens::LensModelKind,
    params: aurastitch_core::lens::LensParams,
    #[serde(default)]
    vignetting: Option<aurastitch_core::photometric::vignetting::VignettingParams>,
    #[serde(default)]
    chromatic_aberration: Option<aurastitch_core::color::ChromaticAberrationParams>,
}

impl LensDatabaseV0 {
    fn migrate_to_v1(self) -> LensDatabaseV1 {
        LensDatabaseV1 {
            version: 1,
            entries: self
                .entries
                .into_iter()
                .map(|entry| LensDbEntryV1 {
                    stable_id: entry.stable_id.clone(),
                    display_name: entry.display_name,
                    camera_make: entry.camera_make,
                    camera_model: entry.camera_model,
                    camera_aliases: Vec::new(),
                    lens_model: entry.lens_model,
                    lens_aliases: Vec::new(),
                    camera_model_any: false,
                    provenance: None,
                    variants: vec![LensDbVariantV1 {
                        stable_id: format!("{}-default", entry.stable_id),
                        label: Some("Default".to_string()),
                        key: LensDbVariantKeyV1::default(),
                        kind: entry.kind,
                        params: entry.params,
                        locks: aurastitch_core::lens::LensLocks::default(),
                        priors: aurastitch_core::lens::LensPriors::default(),
                        rolling_shutter: None,
                        vignetting: entry.vignetting,
                        chromatic_aberration: entry.chromatic_aberration,
                        quality: LensDbQualityMetricsV1::default(),
                        image_size: None,
                    }],
                })
                .collect(),
            backups: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_variant(stable_id: &str, focal: f64, orientation: Option<u8>) -> LensDbVariantV1 {
        LensDbVariantV1 {
            stable_id: stable_id.to_string(),
            label: Some(stable_id.to_string()),
            key: LensDbVariantKeyV1 {
                focal_length_mm: Some(focal),
                focal_length_tolerance_mm: 0.8,
                orientation,
                focus_distance_m: None,
                focus_distance_tolerance_m: DEFAULT_FOCUS_TOLERANCE_M,
            },
            kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
            params: aurastitch_core::lens::LensParams {
                fx: focal * 10.0,
                fy: focal * 10.0,
                cx: 320.0,
                cy: 240.0,
                k1: -0.1,
                k2: 0.01,
                k3: 0.0,
                p1: 0.0,
                p2: 0.0,
                ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
            },
            locks: aurastitch_core::lens::LensLocks::default(),
            priors: aurastitch_core::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
            quality: LensDbQualityMetricsV1 {
                sample_count: 250,
                mean_reprojection_error_px: Some(0.4),
                confidence_score: Some(0.92),
                recommendation: Some("pass".to_string()),
            },
            image_size: None,
        }
    }

    #[test]
    fn apply_variant_rescales_intrinsics_to_target_resolution() {
        let mut variant = sample_variant("v1", 50.0, None);
        variant.image_size = Some((6000, 4000));

        let mut group = aurastitch_core::lens::LensGroup {
            id: "g0".to_string(),
            kind: variant.kind,
            params: aurastitch_core::lens::LensParams::from_image_size_default(6000, 4000),
            locks: aurastitch_core::lens::LensLocks::default(),
            priors: aurastitch_core::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        };

        // Same resolution: intrinsics pass through unchanged.
        apply_variant_to_lens_group(&mut group, &variant, Some((6000, 4000)));
        assert_eq!(group.params.fx, variant.params.fx);
        assert_eq!(group.params.cx, variant.params.cx);

        // Half resolution: fx/fy/cx/cy scale by 0.5; distortion is unchanged.
        apply_variant_to_lens_group(&mut group, &variant, Some((3000, 2000)));
        assert!((group.params.fx - variant.params.fx * 0.5).abs() < 1e-9);
        assert!((group.params.fy - variant.params.fy * 0.5).abs() < 1e-9);
        assert!((group.params.cx - variant.params.cx * 0.5).abs() < 1e-9);
        assert!((group.params.cy - variant.params.cy * 0.5).abs() < 1e-9);
        assert_eq!(group.params.k1, variant.params.k1);
        assert_eq!(group.params.p2, variant.params.p2);

        // Unknown target resolution: legacy behavior (unrescaled).
        let mut group2 = group.clone();
        apply_variant_to_lens_group(&mut group2, &variant, None);
        assert_eq!(group2.params.fx, variant.params.fx);
    }

    fn sample_db() -> LensDatabaseV1 {
        let mut db = LensDatabaseV1 {
            version: 1,
            entries: vec![
                LensDbEntryV1 {
                    stable_id: "canon-r5-24-70-gm2".to_string(),
                    display_name: "Canon R5 + FE 24-70mm F2.8 GM II".to_string(),
                    camera_make: Some("Canon".to_string()),
                    camera_model: "EOS R5".to_string(),
                    camera_aliases: vec![crate::camera_db::CameraIdentityAliasV1 {
                        make: Some("Canon".to_string()),
                        model: "Canon EOS R5".to_string(),
                    }],
                    lens_model: "FE 24-70mm F2.8 GM II".to_string(),
                    lens_aliases: vec!["Sony FE 24-70mm F2.8 GM II".to_string()],
                    camera_model_any: false,
                    provenance: None,
                    variants: vec![
                        sample_variant("24mm-landscape", 24.0, Some(1)),
                        sample_variant("70mm-landscape", 70.0, Some(1)),
                    ],
                },
                LensDbEntryV1 {
                    stable_id: "canon-r5-24-70-gm2-alt".to_string(),
                    display_name: "Canon R5 alt".to_string(),
                    camera_make: Some("Canon".to_string()),
                    camera_model: "EOS R5".to_string(),
                    camera_aliases: Vec::new(),
                    lens_model: "FE 24-70mm F2.8 GM II".to_string(),
                    lens_aliases: Vec::new(),
                    camera_model_any: false,
                    provenance: None,
                    variants: vec![sample_variant("24mm-alt", 24.0, Some(1))],
                },
            ],
            backups: Vec::new(),
        };
        db.normalize_for_save();
        db
    }

    fn sample_query() -> LensDbMatchQueryV1 {
        LensDbMatchQueryV1 {
            camera_make: Some("Canon".to_string()),
            camera_model: Some("EOS R5".to_string()),
            lens_model: Some("FE 24-70mm F2.8 GM II".to_string()),
            focal_length_mm: Some(24.2),
            orientation: Some(1),
            focus_distance_m: None,
        }
        .normalized()
    }

    #[test]
    fn lens_db_roundtrip_is_deterministic() {
        let db = sample_db();
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lens-db.json");
        db.save_json(&path).unwrap();
        let a = std::fs::read_to_string(&path).unwrap();
        db.save_json(&path).unwrap();
        let b = std::fs::read_to_string(&path).unwrap();
        assert_eq!(a, b);
        let loaded = LensDatabaseV1::load_json(&path).unwrap();
        assert_eq!(loaded, db);
    }

    /// User entries serialize exactly as before the factory DB landed: the
    /// `camera_model_any` and `provenance` fields are omitted for user
    /// entries (they only carry values on bundled factory entries).
    #[test]
    fn user_entries_omit_factory_only_fields() {
        let db = sample_db();
        let text = String::from_utf8(serde_json::to_vec_pretty(&db).unwrap()).unwrap();
        assert!(!text.contains("provenance"));
        assert!(!text.contains("camera_model_any"));
    }

    #[test]
    fn lens_db_migrates_v0_to_v1() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lens-db-v0.json");
        let v0 = serde_json::json!({
            "entries": [{
                "stable_id": "legacy-entry",
                "display_name": "Legacy Entry",
                "camera_make": "Canon",
                "camera_model": "EOS R5",
                "lens_model": "EF 24-70mm F2.8L II USM",
                "kind": "PinholeRadtan",
                "params": {"fx": 900.0, "fy": 900.0, "cx": 320.0, "cy": 240.0, "k1": 0.0, "k2": 0.0, "k3": 0.0, "p1": 0.0, "p2": 0.0}
            }]
        });
        std::fs::write(&path, serde_json::to_vec_pretty(&v0).unwrap()).unwrap();
        let loaded = LensDatabaseV1::load_json(&path).unwrap();
        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.entries[0].stable_id, "legacy-entry");
        assert_eq!(
            loaded.entries[0].variants[0].stable_id,
            "legacy-entry-default"
        );
    }

    #[test]
    fn auto_match_prefers_closest_variant_and_exact_camera() {
        let mut db = sample_db();
        db.entries.remove(1);
        let outcome = db.auto_match(&sample_query()).unwrap();
        match outcome {
            LensDbAutoMatchOutcomeV1::Matched(resolved) => {
                assert_eq!(resolved.candidate.entry_stable_id, "canon-r5-24-70-gm2");
                assert_eq!(resolved.candidate.variant_stable_id, "24mm-landscape");
                assert!(resolved.candidate.score.total_score > 0);
                assert!(resolved.candidate.score.focal_length_delta_mm.unwrap() < 0.3);
            }
            other => panic!("expected unique match, got {other:?}"),
        }
    }

    #[test]
    fn auto_match_reports_ambiguous_ties() {
        let db = sample_db();
        let outcome = db.auto_match(&sample_query()).unwrap();
        match outcome {
            LensDbAutoMatchOutcomeV1::Ambiguous(ambiguous) => {
                assert_eq!(ambiguous.candidates.len(), 2);
                assert_eq!(
                    ambiguous.candidates[0].score.total_score,
                    ambiguous.candidates[1].score.total_score
                );
            }
            other => panic!("expected ambiguous result, got {other:?}"),
        }
    }

    #[test]
    fn auto_match_requires_lens_model_and_safe_exif_fallback() {
        let db = sample_db();
        let outcome = db.auto_match(&LensDbMatchQueryV1::default()).unwrap();
        match outcome {
            LensDbAutoMatchOutcomeV1::NoMatch(no_match) => {
                assert_eq!(no_match.reason, LensDbNoMatchReasonV1::MissingExif);
                assert!(!no_match.guidance.is_empty());
            }
            other => panic!("expected no_match, got {other:?}"),
        }
    }

    #[test]
    fn auto_match_respects_orientation_variants() {
        let mut db = sample_db();
        db.entries.truncate(1);
        let mut query = sample_query();
        query.orientation = Some(6);
        let outcome = db.auto_match(&query).unwrap();
        match outcome {
            LensDbAutoMatchOutcomeV1::NoMatch(no_match) => {
                assert_eq!(no_match.reason, LensDbNoMatchReasonV1::NoCompatibleEntries);
            }
            other => panic!("expected no match due to orientation mismatch, got {other:?}"),
        }
    }

    #[test]
    fn save_preview_replaces_variant_with_diff_and_backup() {
        let db = sample_db();
        let group = aurastitch_core::lens::LensGroup {
            id: "g1".to_string(),
            kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
            params: aurastitch_core::lens::LensParams {
                fx: 1234.0,
                fy: 1234.0,
                cx: 321.0,
                cy: 240.0,
                k1: -0.2,
                k2: 0.03,
                k3: 0.0,
                p1: 0.0,
                p2: 0.0,
                ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
            },
            locks: aurastitch_core::lens::LensLocks::default(),
            priors: aurastitch_core::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        };
        let preview = db
            .prepare_save_from_lens_group(
                &group,
                LensDbSaveTargetV1::ReplaceVariant {
                    entry_stable_id: "canon-r5-24-70-gm2".to_string(),
                    variant_stable_id: "24mm-landscape".to_string(),
                },
                LensDbVariantKeyV1 {
                    focal_length_mm: Some(24.0),
                    focal_length_tolerance_mm: 0.5,
                    orientation: Some(1),
                    focus_distance_m: None,
                    focus_distance_tolerance_m: DEFAULT_FOCUS_TOLERANCE_M,
                },
                LensDbQualityMetricsV1 {
                    sample_count: 500,
                    mean_reprojection_error_px: Some(0.2),
                    confidence_score: Some(0.98),
                    recommendation: Some("pass".to_string()),
                },
                &[LensDbCorpusItemV1 {
                    project_id: "project-a".to_string(),
                    lens_group_id: "g1".to_string(),
                    image_ids: vec![0, 1],
                    query: sample_query(),
                }],
                None,
            )
            .unwrap();
        assert!(preview.will_create_backup);
        assert!(preview.backup_id.is_some());
        assert!(!preview.diffs.is_empty());
        assert_eq!(
            preview.compatibility.matching_project_ids,
            vec!["project-a".to_string()]
        );
        assert!(preview
            .diffs
            .iter()
            .any(|diff| diff.field_path == "variant.params.fx"));
    }

    #[test]
    fn commit_save_preview_creates_backup_and_restore_is_reversible() {
        let mut db = sample_db();
        let group = aurastitch_core::lens::LensGroup {
            id: "g1".to_string(),
            kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
            params: aurastitch_core::lens::LensParams {
                fx: 1111.0,
                fy: 1111.0,
                cx: 320.0,
                cy: 240.0,
                k1: -0.05,
                k2: 0.0,
                k3: 0.0,
                p1: 0.0,
                p2: 0.0,
                ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
            },
            locks: aurastitch_core::lens::LensLocks::default(),
            priors: aurastitch_core::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        };
        let preview = db
            .prepare_save_from_lens_group(
                &group,
                LensDbSaveTargetV1::ReplaceVariant {
                    entry_stable_id: "canon-r5-24-70-gm2".to_string(),
                    variant_stable_id: "24mm-landscape".to_string(),
                },
                LensDbVariantKeyV1 {
                    focal_length_mm: Some(24.0),
                    focal_length_tolerance_mm: 0.5,
                    orientation: Some(1),
                    focus_distance_m: None,
                    focus_distance_tolerance_m: DEFAULT_FOCUS_TOLERANCE_M,
                },
                LensDbQualityMetricsV1::default(),
                &[],
                None,
            )
            .unwrap();
        let original = db
            .find_variant("canon-r5-24-70-gm2", "24mm-landscape")
            .unwrap()
            .1
            .clone();
        let err = db.commit_save_preview(&preview, false).unwrap_err();
        assert!(err.to_string().contains("explicit confirmation"));
        db.commit_save_preview(&preview, true).unwrap();
        assert_eq!(db.backups.len(), 1);
        assert_ne!(
            db.find_variant("canon-r5-24-70-gm2", "24mm-landscape")
                .unwrap()
                .1,
            &original
        );
        db.restore_backup(preview.backup_id.as_deref().unwrap())
            .unwrap();
        assert_eq!(
            db.find_variant("canon-r5-24-70-gm2", "24mm-landscape")
                .unwrap()
                .1,
            &original
        );
    }

    #[test]
    fn delete_entry_requires_confirmation_and_restores_recreate_the_entry() {
        let mut db = sample_db();
        let err = db.delete_entry("canon-r5-24-70-gm2", false).unwrap_err();
        assert!(err.to_string().contains("explicit confirmation"));

        db.delete_entry("canon-r5-24-70-gm2", true).unwrap();
        assert!(db.entry_by_id("canon-r5-24-70-gm2").is_none());
        // One backup per variant of the deleted entry.
        assert_eq!(db.backups.len(), 2);
        assert!(db
            .backups
            .iter()
            .all(|b| b.entry_stable_id == "canon-r5-24-70-gm2"));
        assert!(db
            .backups
            .iter()
            .all(|b| b.entry_camera_model.as_deref() == Some("EOS R5")));

        // Restoring one backup recreates the entry (M29 delete flow).
        let backup_id = db.backups[0].backup_id.clone();
        db.restore_backup(&backup_id).unwrap();
        let restored = db.entry_by_id("canon-r5-24-70-gm2").unwrap();
        assert_eq!(restored.display_name, "Canon R5 + FE 24-70mm F2.8 GM II");
        assert_eq!(restored.camera_model, "EOS R5");
        assert_eq!(restored.lens_model, "FE 24-70mm F2.8 GM II");
        assert_eq!(restored.variants.len(), 1);
        assert_eq!(
            restored.variants[0].stable_id,
            db.backups[0].variant.stable_id
        );
    }

    #[test]
    fn delete_entry_unknown_id_fails_without_side_effects() {
        let mut db = sample_db();
        let err = db.delete_entry("missing-entry", true).unwrap_err();
        assert!(err.to_string().contains("missing-entry"));
        assert_eq!(db.entries.len(), 2);
        assert!(db.backups.is_empty());
    }

    #[test]
    fn add_placeholder_entry_creates_a_valid_selectable_row() {
        let mut db = sample_db();
        let before = db.entries.len();
        let stable_id = db.add_placeholder_entry().unwrap();
        assert_eq!(db.entries.len(), before + 1);
        assert_eq!(stable_id, "new-lens-1");
        let entry = db.entry_by_id(&stable_id).unwrap();
        assert!(entry.display_name.starts_with("New lens"));
        assert_eq!(entry.variants.len(), 1);

        // A second add yields a distinct stable id, and the store stays valid.
        let second = db.add_placeholder_entry().unwrap();
        assert_ne!(second, stable_id);
        db.validate_basic().unwrap();
    }

    #[test]
    fn quality_metrics_can_be_derived_from_calibration_analysis() {
        let analysis = aurastitch_core::calibration::CalibrationAnalysis {
            metrics: aurastitch_core::calibration::CalibrationMetrics {
                mean_reprojection_error_px: 0.4,
                rms_reprojection_error_px: 0.6,
                observations: 320,
                tracks: 120,
                residual_histogram: vec![1, 2, 3],
                worst_tracks: Vec::new(),
                coverage: aurastitch_core::calibration::CoverageStats {
                    bins_x: 4,
                    bins_y: 3,
                    by_image: vec![0.8],
                    min: 0.72,
                    mean: 0.81,
                },
            },
            recommendation: aurastitch_core::calibration::CalibrationRecommendation {
                status: aurastitch_core::calibration::CalibrationRecommendationStatus::Pass,
                message: "good".to_string(),
            },
        };
        let metrics = LensDbQualityMetricsV1::from_calibration_analysis(&analysis);
        assert_eq!(metrics.sample_count, 320);
        assert_eq!(metrics.recommendation.as_deref(), Some("pass"));
        assert!(metrics.confidence_score.unwrap() > 0.5);
    }

    fn model_test_group() -> aurastitch_core::lens::LensGroup {
        aurastitch_core::lens::LensGroup {
            id: "lg0".to_string(),
            kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
            params: aurastitch_core::lens::LensParams {
                fx: 1400.0,
                fy: 1400.0,
                cx: 959.5,
                cy: 639.5,
                k1: -0.2,
                k2: 0.05,
                k3: 0.0,
                p1: 0.001,
                p2: -0.002,
                ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
            },
            locks: aurastitch_core::lens::LensLocks::default(),
            priors: aurastitch_core::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }
    }

    /// `set_lens_group_model` pins the shared CLI/desktop lens-model policy:
    /// switching to fisheye re-derives f_eq from the circle at image size,
    /// resets the radtan coefficients, keeps cx/cy, and syncs both kind
    /// fields.
    #[test]
    fn set_lens_group_model_switches_to_fisheye_and_back() {
        let fisheye = aurastitch_core::lens::FisheyeCircleParams {
            format: aurastitch_core::lens::FisheyeFormat::Circular,
            fov_deg: 180.0,
            fisheye_factor: 0.0,
        };
        let mut g = model_test_group();
        crate::lens_db::set_lens_group_model(
            &mut g,
            aurastitch_core::lens::LensModelKind::FisheyeEquidistant,
            fisheye,
            Some((1920, 1280)),
        );
        assert_eq!(
            g.kind,
            aurastitch_core::lens::LensModelKind::FisheyeEquidistant
        );
        assert_eq!(g.params.kind, g.kind);
        assert_eq!(g.params.fisheye, fisheye);
        // f_eq = (1280/2) / (π/2).
        let f_eq = 640.0f64 / (std::f64::consts::FRAC_PI_2);
        assert!((g.params.fx - f_eq).abs() < 1e-9);
        assert!((g.params.fy - f_eq).abs() < 1e-9);
        // Pixel-space shift survives; radtan coefficients reset.
        assert!((g.params.cx - 959.5).abs() < 1e-9);
        assert_eq!(g.params.k1, 0.0);
        assert_eq!(g.params.p2, 0.0);

        // A fov change within fisheye re-derives the focal but keeps the
        // model switch semantics (no further reset of already-zero k).
        let wide = aurastitch_core::lens::FisheyeCircleParams {
            format: aurastitch_core::lens::FisheyeFormat::Circular,
            fov_deg: 210.0,
            fisheye_factor: 0.0,
        };
        crate::lens_db::set_lens_group_model(
            &mut g,
            aurastitch_core::lens::LensModelKind::FisheyeEquidistant,
            wide,
            Some((1920, 1280)),
        );
        let f_eq_210 = 640.0f64 / (105.0f64.to_radians());
        assert!((g.params.fx - f_eq_210).abs() < 1e-9);

        // Switching back to pinhole re-seeds the heuristic focal and resets
        // the (fisheye-domain) distortion coefficients.
        crate::lens_db::set_lens_group_model(
            &mut g,
            aurastitch_core::lens::LensModelKind::PinholeRadtan,
            aurastitch_core::lens::FisheyeCircleParams::default(),
            Some((1920, 1280)),
        );
        assert_eq!(g.kind, aurastitch_core::lens::LensModelKind::PinholeRadtan);
        assert_eq!(g.params.kind, g.kind);
        assert!((g.params.fx - 1280.0 * 0.8 * 1.5).abs() < 1e-9); // max(dim)*0.8
        assert_eq!(g.params.k1, 0.0);
    }

    /// Without an image size the model still switches (kinds stay in sync)
    /// but the focal is left untouched — callers probe the size first.
    #[test]
    fn set_lens_group_model_without_image_size_keeps_focal() {
        let mut g = model_test_group();
        let before_fx = g.params.fx;
        crate::lens_db::set_lens_group_model(
            &mut g,
            aurastitch_core::lens::LensModelKind::FisheyeEquidistant,
            aurastitch_core::lens::FisheyeCircleParams::default(),
            None,
        );
        assert_eq!(
            g.kind,
            aurastitch_core::lens::LensModelKind::FisheyeEquidistant
        );
        assert_eq!(g.params.kind, g.kind);
        assert!((g.params.fx - before_fx).abs() < 1e-9);
        assert_eq!(g.params.k1, 0.0);
    }

    /// `apply_variant_to_lens_group` keeps `params.kind` in sync with the
    /// schema-authoritative `variant.kind` even for inconsistent JSON.
    #[test]
    fn apply_variant_syncs_params_kind_with_variant_kind() {
        let mut variant = sample_variant("sync-kind", 24.0, None);
        variant.kind = aurastitch_core::lens::LensModelKind::FisheyeEquidistant;
        variant.params.kind = aurastitch_core::lens::LensModelKind::PinholeRadtan;
        let mut g = model_test_group();
        crate::lens_db::apply_variant_to_lens_group(&mut g, &variant, None);
        assert_eq!(
            g.kind,
            aurastitch_core::lens::LensModelKind::FisheyeEquidistant
        );
        assert_eq!(
            g.params.kind,
            aurastitch_core::lens::LensModelKind::FisheyeEquidistant
        );
    }
}
