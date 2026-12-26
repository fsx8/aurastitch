//! Read-only importer for PTGui lens-database files (`.ptglensdb`).
//!
//! PTGui stores its per-user lens database as a schema-pinned JSON document
//! with `contenttype = "com.ptgui.lensdatabase"` (the schema of a file written
//! by PTGui 12.22). The importer maps decoded entries onto
//! [`crate::lens_db::LensDbEntryV1`] records so a user's PTGui lens identities
//! (names, EXIF associations, focal lengths) become first-class AuraStitch
//! lens-DB entries.
//!
//! # Read-only, data-only
//!
//! This module never writes PTGui files and never mutates a store; callers
//! decide what to do with the returned entries (the natural flow is appending
//! them to a user [`crate::lens_db::LensDatabaseV1`]).
//!
//! # Field-mapping conventions (documented approximations)
//!
//! - **Projection**: verified string values map as
//!   `rectilinear` → [`aurastitch_core::lens::LensModelKind::PinholeRadtan`],
//!   `circularfisheye` → [`aurastitch_core::lens::LensModelKind::FisheyeEquidistant`]
//!   (inscribed-circle format), `fullframefisheye` → the same kind with the
//!   sensor-diagonal format. Any other projection string is skipped with a
//!   reason rather than guessed.
//! - **Focal / sensor units**: PTGui stores millimeters
//!   (`focallength`, `sensordiagonal`) while our variants store pixel
//!   intrinsics at a recorded `image_size`. The importer derives a nominal
//!   3:2 sensor frame from the diagonal (PTGui's own default sensor is
//!   exactly the 36×24 full-frame diagonal) and derives pixel intrinsics at
//!   the nominal 3000×2000 resolution, recorded in `image_size` so
//!   `apply_variant_to_lens_group` rescales to the actual image size.
//! - **Fisheye FOV**: PTGui fisheye entries carry no FOV; it is derived
//!   from the same facts (`θ_max = coverage_half_width / focal`, equidistant
//!   factor 0 — PTGui's DB schema carries no fisheye-factor field).
//! - **Distortion**: PTGui's `a`/`b`/`c` coefficients belong to a different
//!   radial-polynomial family with a different gauge than our OpenCV-style
//!   radtan terms, so they are NOT
//!   copied — a refit against overlap data is required. Distortion imports
//!   as zero; entries that carried nonzero coefficients are listed in the
//!   report (`distortion_dropped`) so nothing is silently discarded.
//! - **Shift / shear / mirrored / crop**: not modeled by our lens schema;
//!   recorded as per-entry notes when nonzero.
//! - **Identity**: one AuraStitch entry per PTGui lens entry. When the EXIF
//!   associations reference exactly one camera model, it becomes the entry's
//!   camera identity (make from the association); otherwise the entry is
//!   camera-agnostic (`camera_model_any`), mirroring the factory-DB
//!   convention. Association lens-model strings become lens aliases.
//!   The variant focal key uses the entry's own focal length; association
//!   focal variants are not expanded (noted in the module-level report).
//! - **Sensor sizes**: PTGui `sensorsizes` records carry make/model plus a
//!   sensor diagonal only. They import as camera-DB entries by splitting the
//!   diagonal with the same nominal 3:2 convention the lens path uses (the
//!   aspect is not in the PTGui schema — documented approximation). Records
//!   missing make/model/diagonal are skipped with a reason.

use anyhow::Context as _;
use serde::Deserialize;

use crate::camera_db::CameraSensorDbEntryV1;
use crate::lens_db::{
    LensDbEntryV1, LensDbQualityMetricsV1, LensDbVariantKeyV1, LensDbVariantV1,
    CAMERA_MODEL_ANY_PLACEHOLDER,
};

/// `contenttype` of PTGui lens-database documents.
pub const PTGUI_LENS_DATABASE_CONTENT_TYPE: &str = "com.ptgui.lensdatabase";

/// Highest lens-database `fileversion` this importer accepts. Version 2 is
/// the only observed schema (a file written by PTGui 12.22); later
/// versions are rejected rather than parsed speculatively.
pub const PTGUI_LENS_DB_MAX_FILEVERSION: u32 = 2;

/// Nominal pixel resolution the millimeter facts are converted at; recorded
/// in the variant `image_size` so apply-time rescaling works.
const NOMINAL_IMAGE_SIZE: (u32, u32) = (3000, 2000);

#[derive(Debug, Deserialize)]
struct PtGuiLensDatabaseFile {
    contenttype: String,
    #[serde(default)]
    software: Option<String>,
    fileversion: u32,
    // Decoded for schema completeness; consumed only by the version gate
    // above (the reader never acts on the compatibility pair).
    #[allow(dead_code)]
    #[serde(default)]
    compatibleversion: Option<u32>,
    #[allow(dead_code)]
    #[serde(default)]
    compatibleapplication: Option<String>,
    lensdb_v1: PtGuiLensDbV1,
}

#[derive(Debug, Deserialize)]
struct PtGuiLensDbV1 {
    #[serde(default)]
    lenses: Vec<PtGuiLensEntry>,
    #[serde(default)]
    sensorsizes: Vec<PtGuiSensorSize>,
}
#[derive(Debug, Deserialize)]
struct PtGuiLensEntry {
    name: String,
    lens: PtGuiLensParams,
    #[serde(default)]
    shift: Option<PtGuiShift>,
    #[serde(default)]
    shear: Option<PtGuiShear>,
    #[serde(default)]
    exifassociations: Vec<PtGuiExifAssociation>,
}

#[derive(Debug, Deserialize)]
struct PtGuiLensParams {
    projection: String,
    #[serde(default)]
    focallength: Option<f64>,
    #[serde(default)]
    croprectanglesize: Option<f64>,
    #[serde(default)]
    a: Option<f64>,
    #[serde(default)]
    b: Option<f64>,
    #[serde(default)]
    c: Option<f64>,
    #[serde(default)]
    sensordiagonal: Option<f64>,
    #[serde(default)]
    mirrored: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct PtGuiShift {
    #[serde(default)]
    longside: f64,
    #[serde(default)]
    shortside: f64,
}

#[derive(Debug, Deserialize)]
struct PtGuiShear {
    #[serde(default)]
    hshear: f64,
    #[serde(default)]
    vshear: f64,
}

#[derive(Debug, Deserialize)]
struct PtGuiExifAssociation {
    #[serde(default)]
    lensid: Option<PtGuiLensId>,
    #[serde(default)]
    cameramodel: Option<String>,
    // Per-association focal variants are parsed but deliberately not
    // expanded (documented module decision: one variant per PTGui entry).
    #[allow(dead_code)]
    #[serde(default)]
    focallength: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct PtGuiLensId {
    #[serde(default)]
    make: Option<String>,
    #[serde(default)]
    lensmodel: Option<String>,
    // Same deliberate non-expansion as the association focal above.
    #[allow(dead_code)]
    #[serde(default)]
    atfocallength: Option<f64>,
}

/// Sensor-size record: PTGui stores a diagonal only. Imported into the
/// camera DB by splitting the diagonal with the same nominal 3:2 convention
/// the lens path uses (documented approximation — the aspect is not in the
/// PTGui schema).
#[derive(Debug, Deserialize)]
struct PtGuiSensorSize {
    #[serde(default)]
    make: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    sensordiagonal: Option<f64>,
}

/// A PTGui `sensorsizes` record that was not imported, with the reason.
#[derive(Debug, Clone, PartialEq)]
pub struct PtGuiSensorSizeSkipV1 {
    pub make: String,
    pub model: String,
    pub reason: String,
}

/// Result of importing one PTGui lens-database document.
#[derive(Debug, Clone, PartialEq)]
pub struct PtGuiLensDbImportReportV1 {
    /// Imported entries, ready to append to a user
    /// [`crate::lens_db::LensDatabaseV1`] (validated individually).
    pub entries: Vec<LensDbEntryV1>,
    /// PTGui lens entries that were not imported, with the reason.
    pub skipped: Vec<PtGuiLensDbSkipV1>,
    /// Names of imported entries whose PTGui `a`/`b`/`c` distortion was NOT
    /// copied (different polynomial family and gauge — refit required).
    pub distortion_dropped: Vec<String>,
    /// Names of imported entries carrying unmapped geometry (nonzero
    /// shift/shear, mirror flag, crop rectangle).
    pub geometry_notes: Vec<String>,
    /// Number of PTGui `sensorsizes` records seen.
    pub sensor_sizes_seen: usize,
    /// PTGui `sensorsizes` records mapped onto camera-DB entries (diagonal
    /// split with the lens path's nominal 3:2 convention). Callers append
    /// these to the global camera sensor DB; stable IDs already present are
    /// skipped there, so re-imports are idempotent.
    pub sensor_size_entries: Vec<CameraSensorDbEntryV1>,
    /// PTGui `sensorsizes` records that were not imported, with the reason
    /// (missing make/model/diagonal or invalid diagonal).
    pub sensor_sizes_skipped: Vec<PtGuiSensorSizeSkipV1>,
    /// `software` string of the source document, when present.
    pub source_software: Option<String>,
    /// `fileversion` of the source document.
    pub source_fileversion: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PtGuiLensDbSkipV1 {
    pub lens_name: String,
    pub reason: String,
}

/// Parse and import a PTGui lens-database document (raw JSON bytes).
pub fn import_ptgui_lens_db(bytes: &[u8]) -> anyhow::Result<PtGuiLensDbImportReportV1> {
    let file: PtGuiLensDatabaseFile = serde_json::from_slice(bytes)
        .context("parse PTGui lens database JSON (com.ptgui.lensdatabase)")?;
    if file.contenttype != PTGUI_LENS_DATABASE_CONTENT_TYPE {
        anyhow::bail!(
            "not a PTGui lens database: contenttype '{}' (expected '{PTGUI_LENS_DATABASE_CONTENT_TYPE}')",
            file.contenttype
        );
    }
    if file.fileversion == 0 || file.fileversion > PTGUI_LENS_DB_MAX_FILEVERSION {
        anyhow::bail!(
            "unsupported PTGui lens database fileversion {} (this importer reads <= {PTGUI_LENS_DB_MAX_FILEVERSION})",
            file.fileversion
        );
    }

    let mut report = PtGuiLensDbImportReportV1 {
        entries: Vec::new(),
        skipped: Vec::new(),
        distortion_dropped: Vec::new(),
        geometry_notes: Vec::new(),
        sensor_sizes_seen: file.lensdb_v1.sensorsizes.len(),
        sensor_size_entries: Vec::new(),
        sensor_sizes_skipped: Vec::new(),
        source_software: file.software,
        source_fileversion: file.fileversion,
    };

    let mut used_ids = std::collections::BTreeSet::new();
    for entry in file.lensdb_v1.lenses {
        match import_lens_entry(&entry, &mut used_ids) {
            Ok(imported) => {
                if has_distortion(&entry.lens) {
                    report.distortion_dropped.push(entry.name.clone());
                }
                if let Some(note) = unmapped_geometry_note(&entry) {
                    report
                        .geometry_notes
                        .push(format!("{}: {note}", entry.name));
                }
                report.entries.push(imported);
            }
            Err(reason) => report.skipped.push(PtGuiLensDbSkipV1 {
                lens_name: entry.name,
                reason,
            }),
        }
    }

    let mut used_sensor_ids = std::collections::BTreeSet::new();
    for sensor in file.lensdb_v1.sensorsizes {
        match import_sensor_size(&sensor, &mut used_sensor_ids) {
            Ok(mapped) => report.sensor_size_entries.push(mapped),
            Err(skip) => report.sensor_sizes_skipped.push(skip),
        }
    }
    Ok(report)
}

/// Map one PTGui `sensorsizes` record onto a camera-DB entry. PTGui stores
/// only the sensor diagonal; the 3:2 split reuses the lens path's nominal
/// convention (the aspect is not part of the PTGui schema — documented
/// approximation).
fn import_sensor_size(
    sensor: &PtGuiSensorSize,
    used_ids: &mut std::collections::BTreeSet<String>,
) -> Result<CameraSensorDbEntryV1, PtGuiSensorSizeSkipV1> {
    let make = sensor
        .make
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or_default()
        .to_string();
    let model = sensor
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or_default()
        .to_string();
    let diag_mm = sensor.sensordiagonal;

    let reason_for = |reason: &str| PtGuiSensorSizeSkipV1 {
        make: make.clone(),
        model: model.clone(),
        reason: reason.to_string(),
    };
    if make.is_empty() {
        return Err(reason_for("missing make"));
    }
    if model.is_empty() {
        return Err(reason_for("missing model"));
    }
    let diag_mm = match diag_mm {
        Some(d) if d.is_finite() && d > 0.0 => d,
        _ => return Err(reason_for("missing or invalid sensordiagonal")),
    };

    // 36-24 full-frame diagonal = sqrt(36² + 24²).
    const FULL_FRAME_DIAGONAL_MM: f64 = 43.266_615_305_567_87;
    let entry = CameraSensorDbEntryV1 {
        stable_id: unique_stable_id(&format!("{make} {model}"), used_ids),
        make: make.clone(),
        model: model.clone(),
        sensor_width_mm: diag_mm * 36.0 / FULL_FRAME_DIAGONAL_MM,
        sensor_height_mm: diag_mm * 24.0 / FULL_FRAME_DIAGONAL_MM,
        aliases: Vec::new(),
        // User-imported data, not bundled factory data.
        provenance: None,
    };
    entry
        .validate_basic()
        .map_err(|err| reason_for(&format!("mapped entry failed validation: {err:#}")))?;
    Ok(entry)
}

fn has_distortion(lens: &PtGuiLensParams) -> bool {
    [lens.a, lens.b, lens.c]
        .into_iter()
        .any(|v| v.is_some_and(|x| x.abs() > 1e-12))
}

fn unmapped_geometry_note(entry: &PtGuiLensEntry) -> Option<String> {
    let mut notes = Vec::new();
    if let Some(shift) = &entry.shift {
        if shift.longside.abs() > 1e-12 || shift.shortside.abs() > 1e-12 {
            notes.push(format!(
                "lens shift ({}, {}) mm not modeled",
                shift.longside, shift.shortside
            ));
        }
    }
    if let Some(shear) = &entry.shear {
        if shear.hshear.abs() > 1e-12 || shear.vshear.abs() > 1e-12 {
            notes.push(format!(
                "lens shear ({}, {}) not modeled",
                shear.hshear, shear.vshear
            ));
        }
    }
    if entry.lens.mirrored.unwrap_or(false) {
        notes.push("mirrored flag not modeled".to_string());
    }
    if entry.lens.croprectanglesize.is_some() {
        notes.push("crop rectangle size not modeled".to_string());
    }
    if notes.is_empty() {
        None
    } else {
        Some(notes.join("; "))
    }
}

/// Map one PTGui lens entry onto an AuraStitch lens-DB entry. `Err` carries
/// the skip reason.
fn import_lens_entry(
    entry: &PtGuiLensEntry,
    used_ids: &mut std::collections::BTreeSet<String>,
) -> Result<LensDbEntryV1, String> {
    if entry.name.trim().is_empty() {
        return Err("empty lens name".to_string());
    }
    let focal_mm = entry
        .lens
        .focallength
        .filter(|f| f.is_finite() && *f > 0.0)
        .ok_or_else(|| "missing or invalid focallength".to_string())?;
    let diag_mm = entry
        .lens
        .sensordiagonal
        .filter(|d| d.is_finite() && *d > 0.0)
        .ok_or_else(|| "missing or invalid sensordiagonal".to_string())?;

    let (kind, params) = map_projection(&entry.lens.projection, focal_mm, diag_mm)?;

    let (camera_model, camera_make, camera_any, lens_aliases) = association_identity(entry);

    let stable_id = unique_stable_id(&entry.name, used_ids);
    let variant = LensDbVariantV1 {
        stable_id: "default".to_string(),
        label: Some(entry.name.clone()),
        key: LensDbVariantKeyV1 {
            focal_length_mm: Some(focal_mm),
            ..LensDbVariantKeyV1::default()
        },
        kind,
        // Distortion stays zero: PTGui a/b/c are a different polynomial
        // family + gauge (must be refit, not copied) — reported separately.
        params,
        locks: unlocked_lens_locks(),
        priors: aurastitch_core::lens::LensPriors::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
        quality: LensDbQualityMetricsV1::default(),
        image_size: Some(NOMINAL_IMAGE_SIZE),
    };
    let db_entry = LensDbEntryV1 {
        stable_id,
        display_name: entry.name.clone(),
        camera_make,
        camera_model,
        camera_aliases: Vec::new(),
        lens_model: entry.name.clone(),
        lens_aliases,
        camera_model_any: camera_any,
        // User-imported data, not bundled factory data.
        provenance: None,
        variants: vec![variant],
    };
    db_entry
        .validate_basic()
        .map_err(|err| format!("mapped entry failed validation: {err:#}"))?;
    Ok(db_entry)
}

/// Projection-string mapping for the verified PTGui lens-database values.
/// Nominal geometry: 3:2 sensor frame derived from the diagonal (PTGui's
/// default sensor is exactly the 36×24 diagonal), pixel intrinsics at the
/// nominal resolution recorded in `image_size`.
fn map_projection(
    projection: &str,
    focal_mm: f64,
    diag_mm: f64,
) -> Result<
    (
        aurastitch_core::lens::LensModelKind,
        aurastitch_core::lens::LensParams,
    ),
    String,
> {
    use aurastitch_core::lens::{FisheyeCircleParams, FisheyeFormat, LensModelKind};
    // 36-24 full-frame diagonal = sqrt(36² + 24²).
    const FULL_FRAME_DIAGONAL_MM: f64 = 43.266_615_305_567_87;
    let (nom_w, nom_h) = (
        f64::from(NOMINAL_IMAGE_SIZE.0),
        f64::from(NOMINAL_IMAGE_SIZE.1),
    );
    let sensor_w_mm = diag_mm * 36.0 / FULL_FRAME_DIAGONAL_MM;
    let sensor_h_mm = diag_mm * 24.0 / FULL_FRAME_DIAGONAL_MM;

    match projection {
        "rectilinear" => {
            let params = aurastitch_core::lens::LensParams {
                fx: focal_mm / sensor_w_mm * nom_w,
                fy: focal_mm / sensor_h_mm * nom_h,
                cx: (nom_w - 1.0) * 0.5,
                cy: (nom_h - 1.0) * 0.5,
                ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
            };
            Ok((LensModelKind::PinholeRadtan, params))
        }
        "circularfisheye" | "fullframefisheye" => {
            // θ_max = coverage half width / focal (equidistant); the circle
            // spans the short side (circular) or the diagonal (full-frame)
            // of the nominal 3:2 sensor frame.
            let coverage_mm = if projection == "circularfisheye" {
                sensor_h_mm * 0.5
            } else {
                diag_mm * 0.5
            };
            let theta_max_rad = (coverage_mm / focal_mm).clamp(1e-3, std::f64::consts::PI - 1e-3);
            let fisheye = FisheyeCircleParams {
                format: if projection == "circularfisheye" {
                    FisheyeFormat::Circular
                } else {
                    FisheyeFormat::Fullframe
                },
                fov_deg: (2.0 * theta_max_rad).to_degrees(),
                fisheye_factor: 0.0,
            };
            Ok((
                LensModelKind::FisheyeEquidistant,
                aurastitch_core::lens::LensParams::from_fisheye_circle(
                    NOMINAL_IMAGE_SIZE.0,
                    NOMINAL_IMAGE_SIZE.1,
                    fisheye,
                ),
            ))
        }
        other => Err(format!(
            "unmapped lens projection '{other}' (verified: rectilinear, circularfisheye, \
             fullframefisheye)"
        )),
    }
}

/// Identity strings from the entry's EXIF associations: exactly one distinct
/// non-empty camera model pins the entry to that camera; anything else makes
/// the entry camera-agnostic. Association lens-model strings become aliases
/// (deduped, excluding the entry name itself).
fn association_identity(entry: &PtGuiLensEntry) -> (String, Option<String>, bool, Vec<String>) {
    let mut cameras = std::collections::BTreeSet::new();
    let mut makes = std::collections::BTreeSet::new();
    let mut aliases = std::collections::BTreeSet::new();
    for assoc in &entry.exifassociations {
        if let Some(model) = assoc
            .cameramodel
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            cameras.insert(model.to_string());
        }
        if let Some(lensid) = &assoc.lensid {
            if let Some(make) = lensid
                .make
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
            {
                makes.insert(make.to_string());
            }
            if let Some(lens) = lensid
                .lensmodel
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
            {
                aliases.insert(lens.to_string());
            }
        }
    }
    aliases.remove(entry.name.trim());
    let lens_aliases = aliases.into_iter().collect();

    if cameras.len() == 1 {
        let camera_model = cameras.into_iter().next().expect("exactly one");
        let camera_make = {
            let mut makes = makes.into_iter();
            makes.next()
        };
        (camera_model, camera_make, false, lens_aliases)
    } else {
        (
            CAMERA_MODEL_ANY_PLACEHOLDER.to_string(),
            None,
            true,
            lens_aliases,
        )
    }
}

fn unique_stable_id(name: &str, used: &mut std::collections::BTreeSet<String>) -> String {
    let base = format!(
        "ptgui-{}",
        name.trim()
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
    );
    let mut candidate = base.clone();
    let mut suffix = 1u32;
    while !used.insert(candidate.clone()) {
        suffix += 1;
        candidate = format!("{base}-{suffix}");
    }
    candidate
}

/// Imported variants are pure defaults: every parameter stays
/// user-overridable, matching the factory-DB lock policy.
fn unlocked_lens_locks() -> aurastitch_core::lens::LensLocks {
    aurastitch_core::lens::LensLocks {
        fx: false,
        fy: false,
        cx: false,
        cy: false,
        k1: false,
        k2: false,
        k3: false,
        p1: false,
        p2: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The decoded schema shape (synthetic data — the real file's contents
    /// are owner data and never committed).
    const SAMPLE_DB: &str = r#"{
        "contenttype": "com.ptgui.lensdatabase",
        "software": "PTGui 12.22",
        "fileversion": 2,
        "compatibleversion": 1,
        "compatibleapplication": "PTGui 11",
        "lensdb_v1": {
            "lenses": [
                {
                    "name": "12 mm Rectilinear",
                    "lens": {
                        "projection": "rectilinear",
                        "focallength": 12.0,
                        "theoreticalfocallength": null,
                        "croprectanglesize": null,
                        "cropcenteroffset": {"longside": 0, "shortside": 0},
                        "a": 0, "b": 0, "c": 0,
                        "sensordiagonal": 43.26661530556787,
                        "mirrored": false
                    },
                    "shift": {"longside": 0, "shortside": 0},
                    "shear": {"hshear": 0, "vshear": 0},
                    "exifassociations": [
                        {
                            "lensid": {"make": null, "lensid": null,
                                       "lensmodel": "LUMIX G VARIO 12-32/F3.5-5.6",
                                       "atfocallength": 12.0,
                                       "focallengthrange": null,
                                       "minimumaperturerange": null},
                            "cameramodel": "DMC-G81",
                            "focallength": 12.0
                        },
                        {
                            "lensid": {"make": null, "lensid": null,
                                       "lensmodel": "LUMIX G VARIO 12-32/F3.5-5.6",
                                       "atfocallength": 16.0,
                                       "focallengthrange": null,
                                       "minimumaperturerange": null},
                            "cameramodel": "DMC-G81",
                            "focallength": 16.0
                        }
                    ]
                },
                {
                    "name": "8mm Fisheye",
                    "lens": {
                        "projection": "circularfisheye",
                        "focallength": 8.0,
                        "a": 0, "b": 0, "c": 0,
                        "sensordiagonal": 43.26661530556787,
                        "mirrored": false
                    },
                    "exifassociations": []
                },
                {
                    "name": "Distorted UWA",
                    "lens": {
                        "projection": "rectilinear",
                        "focallength": 16.0,
                        "a": -0.0081, "b": 0.0252, "c": 0.00086,
                        "sensordiagonal": 28.0,
                        "mirrored": false
                    },
                    "exifassociations": [
                        {
                            "lensid": {"make": "samsung", "lensid": null,
                                       "lensmodel": "Galaxy UWA",
                                       "atfocallength": 16.0,
                                       "focallengthrange": null,
                                       "minimumaperturerange": null},
                            "cameramodel": "SM-G980F",
                            "focallength": 16.0
                        }
                    ]
                },
                {
                    "name": "Drum Oddity",
                    "lens": {
                        "projection": "drumfisheye",
                        "focallength": 10.0,
                        "a": 0, "b": 0, "c": 0,
                        "sensordiagonal": 43.26661530556787,
                        "mirrored": false
                    },
                    "exifassociations": []
                }
            ],
            "sensorsizes": [
                {"make": "samsung", "model": "SM-S911B", "sensordiagonal": 5.684},
                {"make": "samsung", "model": "", "sensordiagonal": 6.0}
            ]
        }
    }"#;

    #[test]
    fn imports_verified_schema_and_maps_geometry() {
        let report = import_ptgui_lens_db(SAMPLE_DB.as_bytes()).unwrap();
        assert_eq!(report.source_fileversion, 2);
        assert_eq!(report.source_software.as_deref(), Some("PTGui 12.22"));
        assert_eq!(report.sensor_sizes_seen, 2);
        // Sensor sizes import as camera-DB entries: diagonal split with the
        // nominal 3:2 convention (5.684mm diag -> 4.7285 x 3.1523 mm).
        assert_eq!(report.sensor_size_entries.len(), 1);
        let sensor = &report.sensor_size_entries[0];
        assert_eq!(sensor.stable_id, "ptgui-samsung-sm-s911b");
        assert_eq!(sensor.make, "samsung");
        assert_eq!(sensor.model, "SM-S911B");
        assert!((sensor.sensor_width_mm - 5.684 * 36.0 / 43.266_615_305_567_87).abs() < 1e-12);
        assert!((sensor.sensor_height_mm - 5.684 * 24.0 / 43.266_615_305_567_87).abs() < 1e-12);
        assert_eq!(report.sensor_sizes_skipped.len(), 1);
        assert_eq!(report.sensor_sizes_skipped[0].model, "");
        assert!(report.sensor_sizes_skipped[0]
            .reason
            .contains("missing model"));
        assert_eq!(report.entries.len(), 3);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].lens_name, "Drum Oddity");
        assert!(report.skipped[0].reason.contains("drumfisheye"));

        // Rectilinear: 12mm on the nominal full-frame 3:2 sensor at
        // 3000x2000 => fx = 12/36*3000 = 1000, fy = 12/24*2000 = 1000.
        let rect = &report.entries[0];
        assert_eq!(rect.stable_id, "ptgui-12-mm-rectilinear");
        assert_eq!(rect.camera_model, "DMC-G81");
        assert!(!rect.camera_model_any);
        assert!(rect.camera_make.is_none());
        assert_eq!(rect.lens_aliases, vec!["LUMIX G VARIO 12-32/F3.5-5.6"]);
        let variant = &rect.variants[0];
        assert_eq!(
            variant.kind,
            aurastitch_core::lens::LensModelKind::PinholeRadtan
        );
        assert_eq!(variant.key.focal_length_mm, Some(12.0));
        assert_eq!(variant.image_size, Some((3000, 2000)));
        assert!((variant.params.fx - 1000.0).abs() < 1e-9);
        assert!((variant.params.fy - 1000.0).abs() < 1e-9);
        assert_eq!(variant.params.k1, 0.0);

        // Circular fisheye with no associations: camera-agnostic entry, FOV
        // derived from coverage (short side = 24mm => theta_max = 12/8 rad).
        let fisheye = &report.entries[1];
        assert_eq!(fisheye.stable_id, "ptgui-8mm-fisheye");
        assert!(fisheye.camera_model_any);
        assert_eq!(fisheye.camera_model, CAMERA_MODEL_ANY_PLACEHOLDER);
        let fv = &fisheye.variants[0];
        assert_eq!(
            fv.kind,
            aurastitch_core::lens::LensModelKind::FisheyeEquidistant
        );
        let expected_theta = (12.0f64 / 8.0).clamp(1e-3, std::f64::consts::PI - 1e-3);
        assert!((fv.params.fisheye.fov_deg - 2.0 * expected_theta.to_degrees()).abs() < 1e-9);
        assert_eq!(
            fv.params.fisheye.format,
            aurastitch_core::lens::FisheyeFormat::Circular
        );
        assert!(fv.params.fisheye.is_equidistant_factor());

        // Distortion is dropped but reported; single camera pins identity
        // and carries the association make.
        assert_eq!(report.distortion_dropped, vec!["Distorted UWA".to_string()]);
        let distorted = &report.entries[2];
        assert_eq!(distorted.camera_model, "SM-G980F");
        assert_eq!(distorted.camera_make.as_deref(), Some("samsung"));
        assert!(distorted.lens_aliases.contains(&"Galaxy UWA".to_string()));
        assert_eq!(distorted.variants[0].params.k1, 0.0);

        // Every entry is store-valid as-is.
        for entry in &report.entries {
            entry.validate_basic().unwrap();
        }
    }

    #[test]
    fn rejects_wrong_contenttype_and_future_versions() {
        let wrong_type = SAMPLE_DB.replace("\"com.ptgui.lensdatabase\"", "\"com.ptgui.project\"");
        let err = import_ptgui_lens_db(wrong_type.as_bytes()).unwrap_err();
        assert!(format!("{err:#}").contains("not a PTGui lens database"));

        let future = SAMPLE_DB.replace("\"fileversion\": 2", "\"fileversion\": 3");
        let err = import_ptgui_lens_db(future.as_bytes()).unwrap_err();
        assert!(format!("{err:#}").contains("fileversion 3"));

        let v0 = SAMPLE_DB.replace("\"fileversion\": 2", "\"fileversion\": 0");
        assert!(import_ptgui_lens_db(v0.as_bytes()).is_err());
    }

    #[test]
    fn geometry_notes_record_unmapped_fields() {
        let with_shift = r#"{
            "contenttype": "com.ptgui.lensdatabase",
            "fileversion": 2,
            "lensdb_v1": {
                "lenses": [
                    {
                        "name": "TS-E 24",
                        "lens": {
                            "projection": "rectilinear",
                            "focallength": 24.0,
                            "a": 0, "b": 0, "c": 0,
                            "sensordiagonal": 43.26661530556787,
                            "mirrored": true
                        },
                        "shift": {"longside": 0.011, "shortside": 0},
                        "shear": {"hshear": 0, "vshear": 0}
                    }
                ],
                "sensorsizes": []
            }
        }"#;
        let report = import_ptgui_lens_db(with_shift.as_bytes()).unwrap();
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.geometry_notes.len(), 1);
        let note = &report.geometry_notes[0];
        assert!(note.starts_with("TS-E 24:"), "{note}");
        assert!(
            note.contains("shift") && note.contains("mirrored"),
            "{note}"
        );
    }

    #[test]
    fn malformed_documents_fail_cleanly() {
        assert!(import_ptgui_lens_db(b"not json").is_err());
        assert!(import_ptgui_lens_db(b"{}").is_err());
        // Missing the lensdb_v1 payload object.
        let truncated = r#"{
            "contenttype": "com.ptgui.lensdatabase",
            "fileversion": 2
        }"#;
        assert!(import_ptgui_lens_db(truncated.as_bytes()).is_err());
    }

    #[test]
    fn stable_ids_deduplicate() {
        let dup = r#"{
            "contenttype": "com.ptgui.lensdatabase",
            "fileversion": 2,
            "lensdb_v1": {
                "lenses": [
                    {"name": "Same Name!", "lens": {"projection": "rectilinear",
                        "focallength": 12.0, "a": 0, "b": 0, "c": 0,
                        "sensordiagonal": 43.26661530556787}},
                    {"name": "Same Name!", "lens": {"projection": "rectilinear",
                        "focallength": 14.0, "a": 0, "b": 0, "c": 0,
                        "sensordiagonal": 43.26661530556787}}
                ],
                "sensorsizes": []
            }
        }"#;
        let report = import_ptgui_lens_db(dup.as_bytes()).unwrap();
        assert_eq!(report.entries.len(), 2);
        assert_ne!(report.entries[0].stable_id, report.entries[1].stable_id);
        assert!(report.entries[1].stable_id.starts_with("ptgui-same-name--"));
    }

    /// Opt-in real-data check (mirrors the dataset-suite env-gate pattern):
    /// `PTGUI_LENSDB_IMPORT_PATH=<path to a .ptglensdb>` runs the importer
    /// against that file and asserts only structural sanity. Never runs in
    /// CI (no data committed); exists so future PTGui DB schemas can be
    /// re-verified against the local installation in seconds.
    #[test]
    fn real_data_check_when_env_path_set() {
        let Ok(path) = std::env::var("PTGUI_LENSDB_IMPORT_PATH") else {
            eprintln!("skipping: PTGUI_LENSDB_IMPORT_PATH not set");
            return;
        };
        let bytes = std::fs::read(&path).expect("read PTGUI_LENSDB_IMPORT_PATH");
        let report = import_ptgui_lens_db(&bytes).expect("import real lens DB");
        println!(
            "imported {} entries ({} skipped, {} distortion-dropped, {} geometry notes, \
             {} sensor sizes seen; source {})",
            report.entries.len(),
            report.skipped.len(),
            report.distortion_dropped.len(),
            report.geometry_notes.len(),
            report.sensor_sizes_seen,
            report.source_software.as_deref().unwrap_or("?"),
        );
        for entry in &report.entries {
            entry.validate_basic().expect("entry validates");
        }
    }
}
