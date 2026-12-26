use std::{io::BufReader, path::Path};

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MetadataValueSource {
    #[default]
    Missing,
    Exif,
    Xmp,
    Raw,
    Database,
    Override,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct MetadataIssue {
    pub path: String,
    pub field: String,
    pub source: MetadataValueSource,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct CameraSensorDbMatch {
    pub stable_id: String,
    pub payload_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PanoMetadataSummary {
    #[serde(default)]
    pub projection_type: Option<String>,
    #[serde(default)]
    pub full_width_pixels: Option<u32>,
    #[serde(default)]
    pub full_height_pixels: Option<u32>,
    #[serde(default)]
    pub cropped_left_pixels: Option<u32>,
    #[serde(default)]
    pub cropped_top_pixels: Option<u32>,
    #[serde(default)]
    pub cropped_width_pixels: Option<u32>,
    #[serde(default)]
    pub cropped_height_pixels: Option<u32>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CapturePoseSourceKind {
    Drone,
    PhoneImu,
    PanoXmp,
    Compass,
    #[default]
    Generic,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct CapturePoseSummary {
    #[serde(default)]
    pub yaw_deg: Option<f64>,
    #[serde(default)]
    pub pitch_deg: Option<f64>,
    #[serde(default)]
    pub roll_deg: Option<f64>,
    #[serde(default)]
    pub confidence: f32,
    #[serde(default)]
    pub source_kind: CapturePoseSourceKind,
    #[serde(default)]
    pub tags_used: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ExifSummaryProvenance {
    #[serde(default)]
    pub lens_model: MetadataValueSource,
    #[serde(default)]
    pub make_name: MetadataValueSource,
    #[serde(default)]
    pub model_name: MetadataValueSource,
    #[serde(default)]
    pub focal_length_mm: MetadataValueSource,
    #[serde(default)]
    pub focal_length_35mm: MetadataValueSource,
    #[serde(default)]
    pub sensor_width_mm: MetadataValueSource,
    #[serde(default)]
    pub sensor_height_mm: MetadataValueSource,
    #[serde(default)]
    pub orientation: MetadataValueSource,
    #[serde(default)]
    pub capture_time: MetadataValueSource,
    #[serde(default)]
    pub pano: MetadataValueSource,
    #[serde(default)]
    pub capture_pose: MetadataValueSource,
    #[serde(default)]
    pub white_balance_as_shot_neutral: MetadataValueSource,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ExifSummary {
    pub has_exif: bool,
    #[serde(default)]
    pub lens_model: Option<String>,
    #[serde(default)]
    pub make_name: Option<String>,
    #[serde(default)]
    pub model_name: Option<String>,
    #[serde(default)]
    pub focal_length_mm: Option<f64>,
    #[serde(default)]
    pub focal_length_35mm: Option<f64>,
    #[serde(default)]
    pub sensor_width_mm: Option<f64>,
    #[serde(default)]
    pub sensor_height_mm: Option<f64>,
    /// Rough diagonal field-of-view estimate derived from `focal_length_35mm` assuming 35mm full-frame.
    #[serde(default)]
    pub fov_diag_deg_35mm: Option<f64>,
    /// Rough horizontal field-of-view estimate derived from `focal_length_35mm` assuming 35mm full-frame.
    #[serde(default)]
    pub fov_horiz_deg_35mm: Option<f64>,
    /// Estimated white balance temperature in Kelvin.
    #[serde(default)]
    pub white_balance_kelvin: Option<u32>,
    /// As-shot camera-neutral white balance multipliers (DNG `AsShotNeutral`,
    /// tag 0xC628) surfaced from TIFF/EXIF metadata so downstream WB
    /// initialization can seed from a developer-tagged neutral point. 3-4
    /// positive finite values in camera channel order (RGB[E]); `None` when
    /// the container carries no such metadata.
    #[serde(default)]
    pub white_balance_as_shot_neutral: Option<Vec<f64>>,
    /// Exposure time in seconds.
    #[serde(default)]
    pub exposure_time: Option<f64>,
    /// F-number (aperture).
    #[serde(default)]
    pub f_number: Option<f64>,
    /// ISO speed.
    #[serde(default)]
    pub iso: Option<u32>,
    /// EXIF orientation value (1..=8) after normalization.
    #[serde(default)]
    pub orientation: Option<u8>,
    /// Capture timestamp normalized to ISO 8601 when possible.
    #[serde(default)]
    pub capture_time: Option<String>,
    #[serde(default)]
    pub pano: Option<PanoMetadataSummary>,
    #[serde(default)]
    pub capture_pose: Option<CapturePoseSummary>,
    #[serde(default)]
    pub matched_camera_sensor_db: Option<CameraSensorDbMatch>,
    #[serde(default)]
    pub provenance: ExifSummaryProvenance,
    #[serde(default)]
    pub issues: Vec<MetadataIssue>,
}

impl ExifSummary {
    pub fn with_missing_source(mut self) -> Self {
        self.provenance = ExifSummaryProvenance::default();
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensHeuristics {
    pub missing_exif: bool,
    pub exif_unreadable: bool,
    pub missing_lens_model: bool,
    pub fov_diag_deg_35mm: Option<f64>,
    pub fov_horiz_deg_35mm: Option<f64>,
    pub likely_fisheye_or_ultrawide: bool,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct InputAnalysis {
    pub exif: Vec<Option<ExifSummary>>,
    pub lens: Vec<LensHeuristics>,
    pub warnings: Vec<String>,
}

pub fn read_exif_summary(path: &Path) -> Result<Option<ExifSummary>, crate::Error> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // `.insp` (Insta360 360-photo) is a JPEG container with a vendor
    // extension; EXIF is read from the content exactly like .jpg.
    let supported = matches!(ext.as_str(), "jpg" | "jpeg" | "insp" | "tif" | "tiff")
        || crate::raw::RawProcessor::is_raw_extension(&ext)
        || crate::input::is_heif_extension(&ext);
    if !supported {
        return Ok(None);
    }

    let file =
        crate::input_guard::open_regular_file(path).map_err(|source| crate::Error::ReadFile {
            path: path.to_path_buf(),
            source,
        })?;
    let mut bufreader = BufReader::new(file);

    let exif = match exif::Reader::new().read_from_container(&mut bufreader) {
        Ok(v) => v,
        Err(err) => {
            let mut summary = ExifSummary {
                has_exif: false,
                ..Default::default()
            };
            summary.issues.push(MetadataIssue {
                path: display_path(path),
                field: "exif_container".to_string(),
                source: MetadataValueSource::Exif,
                message: format!(
                    "{}: failed to parse EXIF container: {err}",
                    display_path(path)
                ),
            });
            return Ok(Some(summary));
        }
    };

    let mut summary = ExifSummary {
        has_exif: true,
        ..Default::default()
    };

    summary.lens_model = read_text_field(
        path,
        &exif,
        exif::Tag::LensModel,
        "lens_model",
        MetadataValueSource::Exif,
        &mut summary.issues,
    )
    .map(normalize_lens_model);
    if summary.lens_model.is_some() {
        summary.provenance.lens_model = MetadataValueSource::Exif;
    }

    summary.make_name = read_text_field(
        path,
        &exif,
        exif::Tag::Make,
        "make_name",
        MetadataValueSource::Exif,
        &mut summary.issues,
    )
    .map(normalize_camera_make);
    if summary.make_name.is_some() {
        summary.provenance.make_name = MetadataValueSource::Exif;
    }

    summary.model_name = exif
        .get_field(exif::Tag::Model, exif::In::PRIMARY)
        .map(read_ascii_display_string)
        .or_else(|| {
            exif.get_field(exif::Tag(exif::Context::Exif, 0xa431), exif::In::PRIMARY)
                .map(read_ascii_display_string)
        })
        .and_then(|value| normalize_optional_string(&value));
    if summary.model_name.is_some() {
        summary.provenance.model_name = MetadataValueSource::Exif;
    }

    summary.focal_length_mm = read_f64_field(
        path,
        &exif,
        exif::Tag::FocalLength,
        "focal_length_mm",
        &mut summary.issues,
    );
    if summary.focal_length_mm.is_some() {
        summary.provenance.focal_length_mm = MetadataValueSource::Exif;
    }

    summary.focal_length_35mm = read_u32_or_u16_field(
        path,
        &exif,
        exif::Tag::FocalLengthIn35mmFilm,
        "focal_length_35mm",
        &mut summary.issues,
    )
    .map(|v| v as f64);
    if summary.focal_length_35mm.is_some() {
        summary.provenance.focal_length_35mm = MetadataValueSource::Exif;
    }

    summary.orientation = read_orientation_field(path, &exif, &mut summary.issues);
    if summary.orientation.is_some() {
        summary.provenance.orientation = MetadataValueSource::Exif;
    }

    summary.exposure_time = read_f64_field(
        path,
        &exif,
        exif::Tag::ExposureTime,
        "exposure_time",
        &mut summary.issues,
    );
    summary.f_number = read_f64_field(
        path,
        &exif,
        exif::Tag::FNumber,
        "f_number",
        &mut summary.issues,
    );
    summary.iso = read_u32_or_u16_field(
        path,
        &exif,
        exif::Tag::PhotographicSensitivity,
        "iso",
        &mut summary.issues,
    )
    .or_else(|| {
        read_u32_or_u16_field(path, &exif, exif::Tag::ISOSpeed, "iso", &mut summary.issues)
    });

    if let Some(raw_capture_time) = exif
        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
        .map(|f| f.display_value().to_string())
    {
        // Best-effort: if EXIF offset tags are present, fold them into an RFC3339 timestamp.
        // Otherwise, fall back to legacy normalization (naive timestamp).
        let offset_original = read_text_field(
            path,
            &exif,
            exif::Tag(exif::Context::Exif, 0x9011),
            "capture_time_offset",
            MetadataValueSource::Exif,
            &mut summary.issues,
        );
        let subsec_original = read_text_field(
            path,
            &exif,
            exif::Tag(exif::Context::Exif, 0x9291),
            "capture_time_subsec",
            MetadataValueSource::Exif,
            &mut summary.issues,
        );

        summary.capture_time = normalize_capture_time_with_optional_offset(
            path,
            "capture_time",
            &raw_capture_time,
            offset_original.as_deref(),
            subsec_original.as_deref(),
            MetadataValueSource::Exif,
            &mut summary.issues,
        );
        if summary.capture_time.is_some() {
            summary.provenance.capture_time = MetadataValueSource::Exif;
        }
    }

    // Best-effort: surface an AsShotNeutral-style camera-neutral WB point
    // (DNG tag 0xC628, also present on some ACR-developed TIFF exports).
    // Skipped gracefully when absent or malformed. Converting the neutral
    // multipliers to a Kelvin estimate needs the camera color matrix, which
    // is only available on the RAW decode path (raw.rs); here we surface the
    // multipliers themselves.
    if summary.white_balance_as_shot_neutral.is_none() {
        if let Some(field) =
            exif.get_field(exif::Tag(exif::Context::Tiff, 0xC628), exif::In::PRIMARY)
        {
            if let exif::Value::Rational(values) = &field.value {
                let multipliers: Vec<f64> = values
                    .iter()
                    .map(|r| {
                        if r.denom == 0 {
                            f64::NAN
                        } else {
                            r.num as f64 / r.denom as f64
                        }
                    })
                    .collect();
                let valid = (3..=4).contains(&multipliers.len())
                    && multipliers.iter().all(|v| v.is_finite() && *v > 0.0);
                if valid {
                    summary.white_balance_as_shot_neutral = Some(multipliers);
                    summary.provenance.white_balance_as_shot_neutral = MetadataValueSource::Exif;
                }
            }
        }
    }

    // Best-effort: surface EXIF-native capture-pose priors when the XMP
    // packet did not already provide a richer pose (gimbal yaw/pitch/roll).
    // Two channels are read and combined per-axis: the GPS-compass heading
    // (GPSImgDirection(+Ref); the declared "T"/"M" ref is recorded as-is, no
    // declination applied) provides yaw, and the Apple maker-note
    // AccelerationVector provides gravity-derived pitch/roll ("reads iPhone
    // accelerometer and compass data").
    if summary.capture_pose.is_none() {
        let compass = read_exif_gps_capture_pose(path, &exif, &mut summary.issues);
        let apple = read_apple_maker_note_capture_pose(
            path,
            &exif,
            summary.orientation,
            &mut summary.issues,
        );
        summary.capture_pose = combine_exif_capture_poses(compass, apple);
        if summary.capture_pose.is_some() {
            summary.provenance.capture_pose = MetadataValueSource::Exif;
        }
    }

    populate_fov_from_35mm_equivalent(&mut summary);
    Ok(Some(summary))
}

/// Read GPSImgDirection (+ GPSImgDirectionRef) from the EXIF GPS IFD as a
/// yaw-only compass pose prior. Returns `None` when the direction is absent,
/// malformed, or non-finite. Yaw is normalized to [-180, 180] to match the
/// XMP pose normalization (`wrap180` semantics).
fn read_exif_gps_capture_pose(
    path: &Path,
    exif: &exif::Exif,
    issues: &mut Vec<MetadataIssue>,
) -> Option<CapturePoseSummary> {
    let field = exif.get_field(exif::Tag::GPSImgDirection, exif::In::PRIMARY)?;
    let yaw_deg = match &field.value {
        exif::Value::Rational(v) if !v.is_empty() => {
            let r = &v[0];
            if r.denom == 0 {
                None
            } else {
                Some(r.num as f64 / r.denom as f64)
            }
        }
        _ => None,
    }
    .filter(|v| v.is_finite())
    .map(normalize_angle_deg_180);
    let Some(yaw_deg) = yaw_deg else {
        // Malformed direction: record and skip (same style as other fields).
        issues.push(MetadataIssue {
            path: display_path(path),
            field: "capture_pose.yaw_deg".to_string(),
            source: MetadataValueSource::Exif,
            message: "malformed exif GPSImgDirection; could not parse a finite angle".to_string(),
        });
        return None;
    };

    // Reference "T" (true north) / "M" (magnetic north) is declared, never
    // converted: the prior frame uses the declared heading as-is.
    let dir_ref = exif
        .get_field(exif::Tag::GPSImgDirectionRef, exif::In::PRIMARY)
        .and_then(|f| match &f.value {
            exif::Value::Ascii(v) => v.first().map(|b| String::from_utf8_lossy(b).to_string()),
            _ => None,
        })
        .map(|value| value.trim().trim_end_matches('\u{0}').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "T".to_string());

    let mut tags_used = vec!["exif-gps:GPSImgDirection".to_string()];
    tags_used.push(format!("exif-gps:GPSImgDirectionRef={dir_ref}"));

    Some(CapturePoseSummary {
        yaw_deg: Some(yaw_deg),
        pitch_deg: None,
        roll_deg: None,
        // Compass headings are a coarse yaw-only prior. Confidence matches the
        // XMP compass base (0.55) with no single-axis penalty: a compass has
        // no pitch/roll by nature, and the value must clear the metadata
        // placement min-confidence (0.45) to be usable at all.
        confidence: 0.55,
        source_kind: CapturePoseSourceKind::Compass,
        tags_used,
    })
}

/// Wrap an angle to [-180, 180) with -180 folded to +180 (the same `wrap180`
/// convention the XMP pose parser and the grid layout code use).
fn normalize_angle_deg_180(value: f64) -> f64 {
    let wrapped = (value + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped == -180.0 {
        180.0
    } else {
        wrapped
    }
}

// ---------------------------------------------------------------------------
// Apple maker-note motion data (extends ADR-0017's metadata-seeded placement).
//
// kamadak-exif does not decode vendor maker notes: the EXIF MakerNote tag
// (0x927c) surfaces as a raw `Value::Undefined` blob. For Apple the blob is a
// self-contained IFD behind a fixed 14-byte header (metadata-extractor
// `ExifTiffHandler`: signature "Apple iOS\0", IFD at blob offset +14, value
// offsets relative to the blob start; ExifTool `MakerNotes.pm` agrees: Start =
// valuePtr + 14, Base = start - 14). Integer fields follow the PARENT EXIF
// byte order (ExifTool declares ByteOrder 'Unknown' for Apple = inherit;
// metadata-extractor forces big-endian, which is the same thing on real Apple
// files because Apple always writes "MM" EXIF).
//
// The only motion/orientation data Apple writes there is tag 0x0008
// AccelerationVector (SRational64s x3, units of g). ExifTool documents the
// device axes as: positive X toward the left side of the phone, positive Y
// toward the bottom, positive Z into the face of the phone — i.e. out of the
// back, along the rear camera's optical axis. At rest the vector is the
// world-up direction expressed in device coordinates (empirically confirmed
// by The Photo Investigator, the reference ExifTool cites: flat on a table
// screen-up reads <0, 0, +1>, portrait top-up reads <0, -1, 0>). There is no
// Apple maker-note "CameraOrientation" matrix tag (0x000b is BurstUUID), so
// yaw is unobservable from this channel and must come from the compass prior.

const APPLE_MAKER_NOTE_HEADER: &[u8] = b"Apple iOS\0";
/// Entry count of the Apple maker-note IFD sits at this blob offset.
const APPLE_MAKER_NOTE_IFD_OFFSET: usize = 14;
/// AccelerationVector: SRational64s x3 (g), world-up in device coords at rest.
const APPLE_TAG_ACCELERATION_VECTOR: u16 = 0x0008;
/// ImageCaptureType (tag 0x0014, int32s). ExifTool labels 1=ProRAW, 2=Portrait,
/// 10=Photo, 11=Manual Focus, 12=Scene; value 6 is unlabeled there but is the
/// community-observed reading on iPhone Pano output. Used only as a
/// display-axis hint (horizontal pano), and the raw value is recorded
/// verbatim in `tags_used` so the provenance stays auditable.
const APPLE_TAG_IMAGE_CAPTURE_TYPE: u16 = 0x0014;
const APPLE_IMAGE_CAPTURE_TYPE_PANORAMA: i32 = 6;
/// Deterministic cap on maker-note IFD entries (real Apple notes have < 100).
const APPLE_MAKER_NOTE_MAX_ENTRIES: usize = 256;

/// Rear-camera display axes in Apple device coordinates (device XY: +X is the
/// left side of the phone, +Y the bottom) per EXIF orientation value.
///
/// Returns `(display_up, display_right)` — the direction the stored image's
/// up/right axes point in device coordinates. Derivation, anchored on the
/// well-established fact that iPhone portrait photos (phone top up) carry
/// orientation 6, and on the rear camera always looking along device +Z:
/// orientation 6 displays with image up = phone top (-Y), image right = phone
/// right (-X); the native readout (orientation 1, landscape hold with the
/// phone top pointing left) has image up = phone right (-X), image right =
/// phone bottom (+Y); orientations 3/8 are the 180-degree rotations of 1/6.
/// Mirrored variants (2, 4, 5, 7 — front-camera selfies) have no rear-camera
/// mapping and are rejected.
fn apple_display_axes_for_orientation(orientation: u8) -> Option<([f64; 2], [f64; 2])> {
    match orientation {
        1 => Some(([-1.0, 0.0], [0.0, 1.0])),
        3 => Some(([1.0, 0.0], [0.0, -1.0])),
        6 => Some(([0.0, -1.0], [-1.0, 0.0])),
        8 => Some(([0.0, 1.0], [1.0, 0.0])),
        _ => None,
    }
}

/// Horizontal iPhone panoramas are captured with the phone in portrait but
/// stored display-correct (wide strip, typically orientation 1), so their
/// image axes follow the capture hold, not the native sensor readout: image
/// up = phone top (-Y), image right = phone right (-X).
fn apple_panorama_display_axes() -> ([f64; 2], [f64; 2]) {
    ([0.0, -1.0], [-1.0, 0.0])
}

/// Decompose the Apple AccelerationVector into solver-convention pitch/roll
/// (degrees) for the given display axes.
///
/// Convention (matches `rotation_matrix_from_yaw_pitch_roll_deg`): positive
/// pitch depresses the camera below the horizon, positive roll tilts the
/// camera-up toward world -X (a counterclockwise roll seen by the camera).
/// With `a` the world-up direction in device coordinates:
/// - pitch = asin(-a_z): the rear camera looks along device +Z, so the
///   world-up component along the optical axis is exactly the depression
///   sine (orientation-independent);
/// - roll = atan2(a . display_right, a . display_up): the in-plane angle of
///   world-up relative to the stored image's up axis.
///
/// Yaw is unobservable from gravity and intentionally not produced. Returns
/// `None` for non-finite, unscaled (|component| > 2 g), or vanishing vectors.
fn apple_acceleration_to_tilt_deg(
    acceleration: [f64; 3],
    display_up: [f64; 2],
    display_right: [f64; 2],
) -> Option<(f64, f64)> {
    let [x, y, z] = acceleration;
    if !(x.is_finite() && y.is_finite() && z.is_finite()) {
        return None;
    }
    if x.abs() > 2.0 || y.abs() > 2.0 || z.abs() > 2.0 {
        return None;
    }
    let norm = (x * x + y * y + z * z).sqrt();
    if !norm.is_finite() || norm <= 1e-12 {
        return None;
    }
    let (x, y, z) = (x / norm, y / norm, z / norm);
    let pitch_deg = (-z).clamp(-1.0, 1.0).asin().to_degrees();
    let up_component = x * display_up[0] + y * display_up[1];
    let right_component = x * display_right[0] + y * display_right[1];
    let roll_deg = right_component.atan2(up_component).to_degrees();
    Some((pitch_deg, roll_deg))
}

fn apple_read_u16(bytes: &[u8], offset: usize, little_endian: bool) -> Option<u16> {
    let raw = bytes.get(offset..offset + 2)?;
    Some(if little_endian {
        u16::from_le_bytes(raw.try_into().ok()?)
    } else {
        u16::from_be_bytes(raw.try_into().ok()?)
    })
}

fn apple_read_u32(bytes: &[u8], offset: usize, little_endian: bool) -> Option<u32> {
    let raw = bytes.get(offset..offset + 4)?;
    Some(if little_endian {
        u32::from_le_bytes(raw.try_into().ok()?)
    } else {
        u32::from_be_bytes(raw.try_into().ok()?)
    })
}

fn apple_read_i32(bytes: &[u8], offset: usize, little_endian: bool) -> Option<i32> {
    let raw = bytes.get(offset..offset + 4)?;
    Some(if little_endian {
        i32::from_le_bytes(raw.try_into().ok()?)
    } else {
        i32::from_be_bytes(raw.try_into().ok()?)
    })
}

/// One parsed Apple maker-note IFD entry (raw fields only).
struct AppleMakerNoteEntry {
    tag: u16,
    typ: u16,
    count: u32,
    /// The 4-byte value field: inline for small values, else an offset
    /// relative to the maker-note blob start.
    value: [u8; 4],
}

fn apple_parse_maker_note_entries(
    bytes: &[u8],
    little_endian: bool,
) -> Result<Vec<AppleMakerNoteEntry>, &'static str> {
    let count = apple_read_u16(bytes, APPLE_MAKER_NOTE_IFD_OFFSET, little_endian)
        .ok_or("truncated Apple maker note")? as usize;
    if count > APPLE_MAKER_NOTE_MAX_ENTRIES {
        return Err("unreasonable Apple maker note entry count");
    }
    let entries_start = APPLE_MAKER_NOTE_IFD_OFFSET + 2;
    let entries_end = entries_start + count * 12;
    let entries_bytes = bytes
        .get(entries_start..entries_end)
        .ok_or("truncated Apple maker note entry table")?;
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let at = index * 12;
        let tag = apple_read_u16(entries_bytes, at, little_endian)
            .ok_or("truncated Apple maker note entry")?;
        let typ = apple_read_u16(entries_bytes, at + 2, little_endian)
            .ok_or("truncated Apple maker note entry")?;
        let count = apple_read_u32(entries_bytes, at + 4, little_endian)
            .ok_or("truncated Apple maker note entry")?;
        let value = entries_bytes
            .get(at + 8..at + 12)
            .ok_or("truncated Apple maker note entry")?
            .try_into()
            .expect("4-byte slice");
        entries.push(AppleMakerNoteEntry {
            tag,
            typ,
            count,
            value,
        });
    }
    Ok(entries)
}

/// Read the Apple AccelerationVector (tag 0x0008, SRational64s x3) from the
/// maker-note entries. Returns `None` (no error) when the tag is absent so
/// Apple files without motion data keep today's behavior.
fn apple_read_acceleration(
    blob: &[u8],
    entries: &[AppleMakerNoteEntry],
    little_endian: bool,
) -> Result<Option<[f64; 3]>, &'static str> {
    let Some(entry) = entries
        .iter()
        .find(|entry| entry.tag == APPLE_TAG_ACCELERATION_VECTOR)
    else {
        return Ok(None);
    };
    if entry.typ != 10 || entry.count != 3 {
        return Err("unexpected AccelerationVector format");
    }
    let total = 3 * 8;
    let value = if total <= 4 {
        &entry.value[..total]
    } else {
        let offset = apple_read_u32(&entry.value, 0, little_endian)
            .ok_or("malformed AccelerationVector offset")? as usize;
        blob.get(offset..offset + total)
            .ok_or("AccelerationVector out of bounds")?
    };
    let mut components = [0.0f64; 3];
    for (index, component) in components.iter_mut().enumerate() {
        let num = apple_read_i32(value, index * 8, little_endian)
            .ok_or("truncated AccelerationVector")?;
        let denom = apple_read_i32(value, index * 8 + 4, little_endian)
            .ok_or("truncated AccelerationVector")?;
        if denom == 0 {
            return Err("AccelerationVector denominator is zero");
        }
        *component = num as f64 / denom as f64;
        if !component.is_finite() {
            return Err("non-finite AccelerationVector component");
        }
    }
    Ok(Some(components))
}

/// Read ImageCaptureType (tag 0x0014, int32s x1) when present and well-formed.
fn apple_read_image_capture_type(
    entries: &[AppleMakerNoteEntry],
    little_endian: bool,
) -> Option<i32> {
    let entry = entries
        .iter()
        .find(|entry| entry.tag == APPLE_TAG_IMAGE_CAPTURE_TYPE)?;
    if !(entry.typ == 9 || entry.typ == 4) || entry.count != 1 {
        return None;
    }
    apple_read_i32(&entry.value, 0, little_endian)
}

/// Read stored pixel dimensions when present (used to tell horizontal from
/// vertical Apple panoramas). TIFF files carry ImageWidth/ImageLength in
/// IFD0, but JPEG files must not record them there and instead carry
/// PixelXDimension/PixelYDimension in the Exif IFD — which is what real
/// iPhone JPEGs do — so both locations are probed.
fn apple_read_pixel_dimensions(exif: &exif::Exif) -> Option<(u32, u32)> {
    fn read_dimension(exif: &exif::Exif, tag: exif::Tag) -> Option<u32> {
        let field = exif.get_field(tag, exif::In::PRIMARY)?;
        match &field.value {
            exif::Value::Short(v) => v.first().map(|value| *value as u32),
            exif::Value::Long(v) => v.first().copied(),
            _ => None,
        }
    }
    let width = read_dimension(exif, exif::Tag::ImageWidth)
        .or_else(|| read_dimension(exif, exif::Tag::PixelXDimension))?;
    let height = read_dimension(exif, exif::Tag::ImageLength)
        .or_else(|| read_dimension(exif, exif::Tag::PixelYDimension))?;
    (width > 0 && height > 0).then_some((width, height))
}

/// Read the Apple maker-note AccelerationVector as a gravity-derived
/// pitch/roll capture-pose prior.
///
/// Returns `None` without side effects for non-Apple maker notes and for
/// Apple blobs without usable motion data; a structurally broken Apple blob
/// records an issue instead of failing. The summary carries `PhoneImu` with
/// the XMP path's 3-axis-minus-one penalty (0.85 - 0.1 = 0.75) because
/// gravity yields pitch/roll only; a yaw-only compass prior must not mask it,
/// while a full XMP gimbal/pose summary (>= 0.85) still outranks it.
fn read_apple_maker_note_capture_pose(
    path: &Path,
    exif: &exif::Exif,
    orientation: Option<u8>,
    issues: &mut Vec<MetadataIssue>,
) -> Option<CapturePoseSummary> {
    let field = exif.get_field(exif::Tag::MakerNote, exif::In::PRIMARY)?;
    let blob: &[u8] = match &field.value {
        exif::Value::Undefined(value, _) => value,
        _ => return None,
    };
    if !blob.starts_with(APPLE_MAKER_NOTE_HEADER) {
        // Other vendors' maker notes are simply not ours to parse.
        return None;
    }

    let push_issue = |issues: &mut Vec<MetadataIssue>, message: String| {
        issues.push(MetadataIssue {
            path: display_path(path),
            field: "capture_pose.apple_maker_note".to_string(),
            source: MetadataValueSource::Exif,
            message,
        });
    };

    let little_endian = exif.little_endian();
    let entries = match apple_parse_maker_note_entries(blob, little_endian) {
        Ok(entries) => entries,
        Err(reason) => {
            push_issue(issues, format!("malformed Apple maker note: {reason}"));
            return None;
        }
    };
    let acceleration = match apple_read_acceleration(blob, &entries, little_endian) {
        Ok(Some(acceleration)) => acceleration,
        Ok(None) => return None,
        Err(reason) => {
            push_issue(issues, format!("malformed Apple maker note: {reason}"));
            return None;
        }
    };

    // Horizontal panoramas are the target: captured in portrait,
    // stored display-correct. Vertical panoramas (landscape hold) fall back
    // to the orientation mapping, which is already correct for them.
    let image_capture_type = apple_read_image_capture_type(&entries, little_endian);
    let is_panorama = image_capture_type == Some(APPLE_IMAGE_CAPTURE_TYPE_PANORAMA);
    let pano_horizontal = is_panorama
        && apple_read_pixel_dimensions(exif)
            .map(|(width, height)| width > height)
            .unwrap_or(true);
    let axes = if pano_horizontal {
        Some(apple_panorama_display_axes())
    } else {
        let mapped = orientation.and_then(apple_display_axes_for_orientation);
        if mapped.is_none() {
            // Mirrored orientations (front camera) and absent orientation
            // tags leave the display-axis mapping ambiguous: skip rather
            // than seed a wrong roll. Panoramas above already bypass this.
            push_issue(
                issues,
                format!(
                    "Apple AccelerationVector present but the display orientation \
                     is unmappable (orientation {orientation:?}, capture type \
                     {image_capture_type:?}); skipping the gravity prior"
                ),
            );
            return None;
        }
        mapped
    };
    let (display_up, display_right) = axes?;
    let Some((pitch_deg, roll_deg)) =
        apple_acceleration_to_tilt_deg(acceleration, display_up, display_right)
    else {
        push_issue(
            issues,
            "Apple AccelerationVector carries no usable gravity direction \
             (vanishing or out-of-range)"
                .to_string(),
        );
        return None;
    };

    let mut tags_used = vec!["apple-mn:AccelerationVector".to_string()];
    if let Some(capture_type) = image_capture_type {
        tags_used.push(format!("apple-mn:ImageCaptureType={capture_type}"));
    }
    if let Some(orientation) = orientation {
        tags_used.push(format!("exif:Orientation={orientation}"));
    }

    Some(CapturePoseSummary {
        yaw_deg: None,
        pitch_deg: Some(pitch_deg),
        roll_deg: Some(roll_deg),
        confidence: 0.75,
        source_kind: CapturePoseSourceKind::PhoneImu,
        tags_used,
    })
}

/// Combine the EXIF-native capture-pose priors into one summary.
///
/// The GPS compass contributes the yaw that gravity cannot observe, while the
/// Apple accelerometer contributes pitch/roll; when both are present they are
/// merged per-axis into a single full pose at the XMP PhoneImu 3-axis
/// confidence (0.85), so it outranks either single contribution and ties the
/// merge against a full XMP pose deterministically (EXIF primary wins ties
/// per ADR-0017). Single-source summaries pass through unchanged, so images
/// without Apple motion data produce byte-identical results.
fn combine_exif_capture_poses(
    compass: Option<CapturePoseSummary>,
    apple: Option<CapturePoseSummary>,
) -> Option<CapturePoseSummary> {
    match (compass, apple) {
        (None, None) => None,
        (Some(pose), None) => Some(pose),
        (None, pose) => pose,
        (Some(compass), Some(apple)) => {
            let mut tags_used = apple.tags_used.clone();
            tags_used.extend(compass.tags_used.iter().cloned());
            tags_used.sort();
            tags_used.dedup();
            Some(CapturePoseSummary {
                yaw_deg: compass.yaw_deg.or(apple.yaw_deg),
                pitch_deg: apple.pitch_deg.or(compass.pitch_deg),
                roll_deg: apple.roll_deg.or(compass.roll_deg),
                confidence: 0.85,
                source_kind: CapturePoseSourceKind::PhoneImu,
                tags_used,
            })
        }
    }
}

pub fn lens_heuristics(exif: Option<&ExifSummary>) -> LensHeuristics {
    let mut reasons = Vec::new();
    let mut missing_exif = false;
    let mut exif_unreadable = false;
    let mut missing_lens_model = false;
    let mut fov_diag_deg_35mm = None;
    let mut fov_horiz_deg_35mm = None;

    let Some(exif) = exif else {
        missing_exif = true;
        reasons.push("no EXIF parsed (unsupported format or missing metadata)".to_string());
        return LensHeuristics {
            missing_exif,
            exif_unreadable,
            missing_lens_model,
            fov_diag_deg_35mm,
            fov_horiz_deg_35mm,
            likely_fisheye_or_ultrawide: false,
            reasons,
        };
    };

    if !exif.has_exif {
        exif_unreadable = true;
        reasons.push("file format supports EXIF but EXIF was not readable".to_string());
    }

    if exif.lens_model.is_none() {
        missing_lens_model = true;
        reasons.push("missing LensModel".to_string());
    }

    let mut likely = false;

    if let Some(model) = exif.lens_model.as_deref() {
        let lower = model.to_ascii_lowercase();
        if lower.contains("fisheye") {
            likely = true;
            reasons.push("LensModel contains 'fisheye'".to_string());
        }
    }

    if let Some(v) = exif.fov_diag_deg_35mm {
        fov_diag_deg_35mm = Some(v);
        if v >= 100.0 {
            likely = true;
            reasons.push(format!(
                "very wide estimated diagonal FOV ({v:.1} deg; derived from 35mm equiv) suggests ultra-wide/fisheye"
            ));
        }
    }
    if let Some(v) = exif.fov_horiz_deg_35mm {
        fov_horiz_deg_35mm = Some(v);
    }

    if let Some(f35) = exif.focal_length_35mm {
        if f35 > 0.0 && f35 <= 18.0 {
            likely = true;
            reasons.push(format!(
                "very wide focal length (35mm equiv {:.1}mm) suggests ultra-wide/fisheye",
                f35
            ));
        }
    }

    LensHeuristics {
        missing_exif,
        exif_unreadable,
        missing_lens_model,
        fov_diag_deg_35mm,
        fov_horiz_deg_35mm,
        likely_fisheye_or_ultrawide: likely,
        reasons,
    }
}

pub fn analyze_inputs(
    inputs: &[std::path::PathBuf],
    force: bool,
    allow_fisheye: bool,
) -> Result<InputAnalysis, crate::Error> {
    let mut exif = Vec::with_capacity(inputs.len());
    let mut lens = Vec::with_capacity(inputs.len());
    let mut warnings = Vec::new();

    let mut blocked = false;

    for input in inputs {
        let summary = read_exif_summary(input.as_path())?;
        let heur = lens_heuristics(summary.as_ref());

        if heur.missing_exif {
            warnings.push(format!(
                "{}: missing EXIF; lens heuristics may be incomplete",
                input.display()
            ));
        }
        if heur.exif_unreadable {
            warnings.push(format!(
                "{}: EXIF unreadable; lens heuristics may be incomplete",
                input.display()
            ));
        }
        if heur.missing_lens_model {
            warnings.push(format!("{}: missing LensModel", input.display()));
        }

        if let Some(summary) = summary.as_ref() {
            for issue in &summary.issues {
                warnings.push(issue.message.clone());
            }
        }

        if heur.likely_fisheye_or_ultrawide && !force && !allow_fisheye {
            blocked = true;
            if let Some(fov) = heur.fov_diag_deg_35mm {
                warnings.push(format!(
                    "{}: lens heuristics suggest fisheye/ultra-wide (diag FOV~{fov:.1} deg); pass --force to continue",
                    input.display()
                ));
            } else {
                warnings.push(format!(
                    "{}: lens heuristics suggest fisheye/ultra-wide; pass --force to continue",
                    input.display()
                ));
            }
        }

        exif.push(summary);
        lens.push(heur);
    }

    if blocked && !force {
        return Err(crate::Error::LensHeuristicsBlocked { warnings });
    }

    Ok(InputAnalysis {
        exif,
        lens,
        warnings,
    })
}

pub fn populate_fov_from_35mm_equivalent(summary: &mut ExifSummary) {
    let (fov_diag_deg_35mm, fov_horiz_deg_35mm) = match summary.focal_length_35mm {
        Some(f35) if f35 > 0.0 => {
            let sensor_diag_mm = (36.0_f64 * 36.0 + 24.0_f64 * 24.0).sqrt();
            let sensor_w_mm = 36.0_f64;
            (
                Some(fov_deg(sensor_diag_mm, f35)),
                Some(fov_deg(sensor_w_mm, f35)),
            )
        }
        _ => (None, None),
    };
    summary.fov_diag_deg_35mm = fov_diag_deg_35mm;
    summary.fov_horiz_deg_35mm = fov_horiz_deg_35mm;
}

pub fn derive_35mm_equivalent_from_sensor(summary: &mut ExifSummary) {
    if summary.focal_length_35mm.is_some() {
        populate_fov_from_35mm_equivalent(summary);
        return;
    }
    let Some(focal_length_mm) = summary
        .focal_length_mm
        .filter(|v| v.is_finite() && *v > 0.0)
    else {
        return;
    };
    let Some(sensor_width_mm) = summary
        .sensor_width_mm
        .filter(|v| v.is_finite() && *v > 0.0)
    else {
        return;
    };
    let Some(sensor_height_mm) = summary
        .sensor_height_mm
        .filter(|v| v.is_finite() && *v > 0.0)
    else {
        return;
    };

    let sensor_diag_mm =
        (sensor_width_mm * sensor_width_mm + sensor_height_mm * sensor_height_mm).sqrt();
    if !(sensor_diag_mm.is_finite() && sensor_diag_mm > 0.0) {
        return;
    }
    let full_frame_diag_mm = (36.0_f64 * 36.0 + 24.0_f64 * 24.0).sqrt();
    summary.focal_length_35mm = Some(focal_length_mm * (full_frame_diag_mm / sensor_diag_mm));
    populate_fov_from_35mm_equivalent(summary);
}

fn display_path(path: &Path) -> String {
    path.display().to_string()
}

/// Read an EXIF ASCII string from the raw value bytes instead of the
/// `Display` rendering. kamadak-exif's `Display` impl for `Value::Ascii`
/// wraps every segment in literal double quotes; treating that rendering as
/// data silently broke exact-match camera/lens-DB lookups (the quotes made
/// every stored model/lens string differ from its DB entry) and leaked
/// quotes into project metadata. Multi-segment values (NUL-separated) use
/// the first segment with trailing NULs trimmed; non-ASCII values fall back
/// to the `Display` rendering, where the quote-strip guard in
/// `normalize_optional_string` still applies.
fn read_ascii_display_string(field: &exif::Field) -> String {
    if let exif::Value::Ascii(v) = &field.value {
        if let Some(bytes) = v.first() {
            let end = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
            return String::from_utf8_lossy(&bytes[..end]).into_owned();
        }
    }
    field.display_value().to_string()
}

fn read_text_field(
    path: &Path,
    exif: &exif::Exif,
    tag: exif::Tag,
    field_name: &str,
    source: MetadataValueSource,
    issues: &mut Vec<MetadataIssue>,
) -> Option<String> {
    exif.get_field(tag, exif::In::PRIMARY)
        .map(read_ascii_display_string)
        .and_then(|value| {
            let normalized = normalize_optional_string(&value);
            if normalized.is_none() {
                issues.push(MetadataIssue {
                    path: display_path(path),
                    field: field_name.to_string(),
                    source,
                    message: format!(
                        "{}: malformed {field_name}; value was empty after normalization",
                        display_path(path)
                    ),
                });
            }
            normalized
        })
}

fn read_f64_field(
    path: &Path,
    exif: &exif::Exif,
    tag: exif::Tag,
    field_name: &str,
    issues: &mut Vec<MetadataIssue>,
) -> Option<f64> {
    let field = exif.get_field(tag, exif::In::PRIMARY)?;
    let value = match field.value {
        exif::Value::Rational(ref v) if !v.is_empty() => Some(v[0].to_f64()),
        exif::Value::SRational(ref v) if !v.is_empty() => Some(v[0].to_f64()),
        _ => None,
    };
    match value {
        Some(v) if v.is_finite() && v > 0.0 => Some(v),
        _ => {
            issues.push(MetadataIssue {
                path: display_path(path),
                field: field_name.to_string(),
                source: MetadataValueSource::Exif,
                message: format!(
                    "{}: malformed {field_name}; could not parse a positive numeric value",
                    display_path(path)
                ),
            });
            None
        }
    }
}

fn read_u32_or_u16_field(
    path: &Path,
    exif: &exif::Exif,
    tag: exif::Tag,
    field_name: &str,
    issues: &mut Vec<MetadataIssue>,
) -> Option<u32> {
    let field = exif.get_field(tag, exif::In::PRIMARY)?;
    let value = match field.value {
        exif::Value::Short(ref v) if !v.is_empty() => Some(v[0] as u32),
        exif::Value::Long(ref v) if !v.is_empty() => Some(v[0]),
        _ => None,
    };
    match value {
        Some(v) if v > 0 => Some(v),
        _ => {
            issues.push(MetadataIssue {
                path: display_path(path),
                field: field_name.to_string(),
                source: MetadataValueSource::Exif,
                message: format!(
                    "{}: malformed {field_name}; could not parse a positive integer value",
                    display_path(path)
                ),
            });
            None
        }
    }
}

fn read_orientation_field(
    path: &Path,
    exif: &exif::Exif,
    issues: &mut Vec<MetadataIssue>,
) -> Option<u8> {
    let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    let value = match field.value {
        exif::Value::Short(ref v) if !v.is_empty() => Some(v[0]),
        exif::Value::Long(ref v) if !v.is_empty() => u16::try_from(v[0]).ok(),
        _ => None,
    };
    match value
        .and_then(|v| u8::try_from(v).ok())
        .filter(|v| (1..=8).contains(v))
    {
        Some(v) => Some(v),
        None => {
            issues.push(MetadataIssue {
                path: display_path(path),
                field: "orientation".to_string(),
                source: MetadataValueSource::Exif,
                message: format!(
                    "{}: malformed orientation; expected an EXIF orientation value in 1..=8",
                    display_path(path)
                ),
            });
            None
        }
    }
}

pub fn normalize_optional_string(value: &str) -> Option<String> {
    let filtered: String = value
        .chars()
        .filter(|c| *c == '\t' || *c == '\n' || !c.is_control())
        .collect();
    let collapsed = filtered.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    // Guard for any rendering path that still wraps ASCII values in quotes
    // (kamadak-exif's `Display` does): strip exactly one wrapping pair so
    // quoting is never mistaken for data. Unbalanced quotes are kept as-is.
    let unquoted = match trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(inner) => inner.trim(),
        None => trimmed,
    };
    if unquoted.is_empty() {
        None
    } else {
        Some(unquoted.to_string())
    }
}

pub fn normalize_camera_make(value: String) -> String {
    let normalized = normalize_optional_string(&value).unwrap_or(value);
    let lower = normalized.to_ascii_lowercase();
    if lower.contains("canon") {
        "Canon".to_string()
    } else if lower.contains("nikon") {
        "Nikon".to_string()
    } else if lower.contains("sony") {
        "Sony".to_string()
    } else if lower.contains("fujifilm") {
        "FUJIFILM".to_string()
    } else if lower.contains("gopro") {
        "GoPro".to_string()
    } else {
        normalized
    }
}

pub fn normalize_camera_model(value: String) -> String {
    normalize_optional_string(&value).unwrap_or(value)
}

pub fn normalize_lens_model(value: String) -> String {
    normalize_optional_string(&value).unwrap_or(value)
}

pub fn normalize_capture_time(
    path: &Path,
    field_name: &str,
    value: &str,
    source: MetadataValueSource,
    issues: &mut Vec<MetadataIssue>,
) -> Option<String> {
    let value = normalize_optional_string(value)?;

    let rfc3339 = DateTime::parse_from_rfc3339(&value).map(|dt| {
        dt.with_timezone(&Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    });
    if let Ok(ts) = rfc3339 {
        return Some(ts);
    }

    for fmt in [
        "%Y:%m:%d %H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(&value, fmt) {
            return Some(dt.format("%Y-%m-%dT%H:%M:%S").to_string());
        }
    }

    issues.push(MetadataIssue {
        path: display_path(path),
        field: field_name.to_string(),
        source,
        message: format!(
            "{}: malformed {field_name}; could not normalize timestamp '{value}'",
            display_path(path)
        ),
    });
    None
}

fn normalize_capture_time_with_optional_offset(
    path: &Path,
    field_name: &str,
    capture_time: &str,
    offset_time_original: Option<&str>,
    subsec_time_original: Option<&str>,
    source: MetadataValueSource,
    issues: &mut Vec<MetadataIssue>,
) -> Option<String> {
    let base = normalize_capture_time(path, field_name, capture_time, source, issues);
    let Some(offset_raw) = offset_time_original.and_then(normalize_optional_string) else {
        return base;
    };
    let base = base?;

    // Only apply offset folding when the base is a naive timestamp (no timezone marker).
    if base.ends_with('Z') || base.contains('+') || base.rfind('-').is_some_and(|i| i > 10) {
        return Some(base);
    }

    // Support "+HH:MM" / "-HH:MM" offsets.
    let offset_ok = {
        let b = offset_raw.as_bytes();
        b.len() == 6
            && (b[0] == b'+' || b[0] == b'-')
            && b[3] == b':'
            && b[1].is_ascii_digit()
            && b[2].is_ascii_digit()
            && b[4].is_ascii_digit()
            && b[5].is_ascii_digit()
    };
    if !offset_ok {
        issues.push(MetadataIssue {
            path: display_path(path),
            field: format!("{field_name}_offset"),
            source,
            message: format!(
                "{}: malformed {field_name} offset; expected +HH:MM or -HH:MM, got '{}'",
                display_path(path),
                offset_raw
            ),
        });
        return Some(base);
    }

    let mut combined = base;
    if let Some(subsec) = subsec_time_original.and_then(normalize_optional_string) {
        // Keep digits only; limit to millisecond precision for determinism.
        let digits: String = subsec.chars().filter(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let ms = if digits.len() >= 3 {
                digits[..3].to_string()
            } else if digits.len() == 2 {
                // e.g. "12" -> "120" (fractional seconds)
                format!("{}0", digits)
            } else {
                format!("{}00", digits)
            };
            combined = format!("{combined}.{ms}");
        }
    }
    let combined = format!("{combined}{offset_raw}");
    normalize_capture_time(path, field_name, &combined, source, issues).or(Some(combined))
}

fn fov_deg(sensor_mm: f64, focal_mm: f64) -> f64 {
    let theta = 2.0 * (sensor_mm / (2.0 * focal_mm)).atan();
    theta * (180.0 / std::f64::consts::PI)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lens_heuristics_missing_exif_is_flagged() {
        let h = lens_heuristics(None);
        assert!(h.missing_exif);
        assert!(!h.likely_fisheye_or_ultrawide);
        assert!(!h.reasons.is_empty());
    }

    #[test]
    fn lens_heuristics_wide_35mm_equiv_is_flagged() {
        let sensor_diag_mm = (36.0_f64 * 36.0 + 24.0_f64 * 24.0).sqrt();
        let exif = ExifSummary {
            has_exif: true,
            lens_model: None,
            focal_length_mm: Some(4.0),
            focal_length_35mm: Some(16.0),
            fov_diag_deg_35mm: Some(fov_deg(sensor_diag_mm, 16.0)),
            fov_horiz_deg_35mm: Some(fov_deg(36.0, 16.0)),
            ..Default::default()
        };

        let h = lens_heuristics(Some(&exif));
        assert!(h.missing_lens_model);
        assert!(h.likely_fisheye_or_ultrawide);
        assert!(h.fov_diag_deg_35mm.unwrap() >= 100.0);
    }

    #[test]
    fn lens_heuristics_lens_model_fisheye_is_flagged() {
        let exif = ExifSummary {
            has_exif: true,
            lens_model: Some("Super Fisheye 8mm".to_string()),
            ..Default::default()
        };

        let h = lens_heuristics(Some(&exif));
        assert!(h.likely_fisheye_or_ultrawide);
    }

    #[test]
    fn read_exif_summary_unsupported_extension_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.ppm");
        std::fs::write(&path, b"P3\n1 1\n255\n0 0 0\n").unwrap();
        let exif = read_exif_summary(&path).unwrap();
        assert!(exif.is_none());
    }

    #[test]
    fn read_exif_summary_invalid_jpeg_is_marked_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.jpg");
        std::fs::write(&path, b"not-a-jpeg").unwrap();
        let exif = read_exif_summary(&path).unwrap().unwrap();
        assert!(!exif.has_exif);
        assert!(exif.lens_model.is_none());
        assert_eq!(exif.issues.len(), 1);
        assert!(exif.issues[0].message.contains("image.jpg"));
    }

    /// Minimal little-endian TIFF whose IFD0 carries tag 0xC628
    /// (AsShotNeutral) as 3 RATIONALs.
    fn make_tiff_with_as_shot_neutral(
        entries: [(u16, u16, u32, u32); 1],
        rationals: [(u32, u32); 3],
    ) -> Vec<u8> {
        let header_len = 8usize;
        let ifd0_len = 2 + entries.len() * 12 + 4;
        let rational_offset = header_len + ifd0_len;

        let mut out = Vec::new();
        out.extend_from_slice(b"II");
        out.extend_from_slice(&42u16.to_le_bytes());
        out.extend_from_slice(&(header_len as u32).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, typ, count, value) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&typ.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(out.len(), rational_offset);
        for (num, den) in rationals {
            out.extend_from_slice(&num.to_le_bytes());
            out.extend_from_slice(&den.to_le_bytes());
        }
        out
    }

    #[test]
    fn read_exif_summary_surfaces_as_shot_neutral_multipliers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("developer.tif");
        let bytes = make_tiff_with_as_shot_neutral(
            [(0xC628, 5, 3, rational_offset_bytes())],
            [(1, 2), (1, 1), (2, 1)],
        );
        std::fs::write(&path, bytes).unwrap();

        let summary = read_exif_summary(&path).unwrap().unwrap();
        let multipliers = summary
            .white_balance_as_shot_neutral
            .expect("AsShotNeutral should be surfaced");
        assert_eq!(multipliers, vec![0.5, 1.0, 2.0]);
        assert_eq!(
            summary.provenance.white_balance_as_shot_neutral,
            MetadataValueSource::Exif
        );
    }

    #[test]
    fn read_exif_summary_skips_malformed_as_shot_neutral() {
        let dir = tempfile::tempdir().unwrap();
        // den == 0 makes every multiplier non-finite -> skipped gracefully.
        let path = dir.path().join("broken-developer.tif");
        let bytes = make_tiff_with_as_shot_neutral(
            [(0xC628, 5, 3, rational_offset_bytes())],
            [(1, 0), (1, 1), (2, 1)],
        );
        std::fs::write(&path, bytes).unwrap();

        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert!(summary.white_balance_as_shot_neutral.is_none());
        assert_eq!(
            summary.provenance.white_balance_as_shot_neutral,
            MetadataValueSource::Missing
        );
    }

    fn rational_offset_bytes() -> u32 {
        8 + 2 + 12 + 4
    }

    #[test]
    fn read_exif_summary_absent_as_shot_neutral_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plain.tif");
        // ImageWidth (SHORT, inline value) only: no WB metadata at all.
        let bytes = make_tiff_with_as_shot_neutral([(0x0100, 3, 1, 2)], [(0, 0), (0, 0), (0, 0)]);
        std::fs::write(&path, bytes).unwrap();

        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert!(summary.white_balance_as_shot_neutral.is_none());
    }

    /// Minimal little-endian TIFF shaped like a real camera file: IFD0
    /// carries Make (0x010F) and Model (0x0110) as ASCII blobs plus the
    /// Exif sub-IFD pointer (0x8769), and the Exif sub-IFD carries
    /// LensModel (0xA434).
    fn make_tiff_with_ascii_text_tags() -> Vec<u8> {
        let make = b"Canon\0";
        let model = b"Canon EOS 40D\0";
        let lens = b"EF17-40mm f/4L\0";

        let header_len = 8usize;
        let ifd0_len = 2 + 3 * 12 + 4;
        let exif_ifd_offset = (header_len + ifd0_len) as u32;
        let exif_ifd_len = 2 + 12 + 4;
        let make_offset = exif_ifd_offset + exif_ifd_len;
        let model_offset = make_offset + make.len() as u32;
        let lens_offset = model_offset + model.len() as u32;

        let mut out = Vec::new();
        out.extend_from_slice(b"II");
        out.extend_from_slice(&42u16.to_le_bytes());
        out.extend_from_slice(&(header_len as u32).to_le_bytes());
        // IFD0: Make, Model, Exif sub-IFD pointer (ascending tag order).
        out.extend_from_slice(&3u16.to_le_bytes());
        for (tag, typ, count, value) in [
            (0x010Fu16, 2u16, make.len() as u32, make_offset),
            (0x0110u16, 2u16, model.len() as u32, model_offset),
            (0x8769u16, 4u16, 1u32, exif_ifd_offset), // LONG, inline
        ] {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&typ.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        // Exif sub-IFD: LensModel.
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&0xA434u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes()); // ASCII
        out.extend_from_slice(&(lens.len() as u32).to_le_bytes());
        out.extend_from_slice(&lens_offset.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(make);
        out.extend_from_slice(model);
        out.extend_from_slice(lens);
        out
    }

    #[test]
    fn exif_ascii_text_fields_are_read_from_value_bytes_not_display() {
        // Regression (independent review 2026-11-08 §2.1): kamadak-exif's
        // `Display` for `Value::Ascii` wraps values in literal double
        // quotes; reading the rendering as data stored `"Canon EOS 40D"` as
        // the model and silently disabled exact-match camera/lens-DB
        // lookups. The values must be read from the raw bytes instead.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("camera.tif");
        std::fs::write(&path, make_tiff_with_ascii_text_tags()).unwrap();

        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert_eq!(summary.make_name.as_deref(), Some("Canon"));
        assert_eq!(summary.model_name.as_deref(), Some("Canon EOS 40D"));
        assert_eq!(summary.lens_model.as_deref(), Some("EF17-40mm f/4L"));
    }

    #[test]
    fn exif_text_fields_from_real_camera_fixture_are_unquoted() {
        // End-to-end guard on a real JPEG written by a real camera (the
        // committed keystone fixture). Same regression as the synthetic
        // TIFF test above; the HEIF path is covered by the macOS HEIF test.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../aurastitch-tests/datasets/real-boat/boat1.jpg");
        let summary = read_exif_summary(&path)
            .expect("exif summary readable")
            .expect("fixture carries exif");
        assert_eq!(summary.make_name.as_deref(), Some("Canon"));
        assert_eq!(summary.model_name.as_deref(), Some("Canon EOS 40D"));
        assert_eq!(summary.lens_model.as_deref(), Some("17-50mm"));
    }

    #[test]
    fn normalize_optional_string_strips_one_wrapping_quote_pair() {
        // Guard for any path that still sees the quoted `Display` rendering.
        assert_eq!(
            normalize_optional_string("\"Canon EOS 40D\"").as_deref(),
            Some("Canon EOS 40D")
        );
        assert_eq!(
            normalize_optional_string("  \" spaced \"  ").as_deref(),
            Some("spaced")
        );
        // Unbalanced and interior quotes are data, not wrappers.
        assert_eq!(
            normalize_optional_string("\"Canon EOS 40D").as_deref(),
            Some("\"Canon EOS 40D")
        );
        assert_eq!(
            normalize_optional_string("\"Canon").as_deref(),
            Some("\"Canon")
        );
        assert_eq!(
            normalize_optional_string("a \"quoted\" bit").as_deref(),
            Some("a \"quoted\" bit")
        );
        assert!(normalize_optional_string("\"\"").is_none());
    }

    #[test]
    fn analyze_inputs_emits_missing_exif_warning() {
        let inputs = vec![std::path::PathBuf::from("image.png")];
        let analysis = analyze_inputs(&inputs, true, false).unwrap();
        assert_eq!(analysis.exif.len(), 1);
        assert_eq!(analysis.lens.len(), 1);
        assert!(
            analysis.warnings.iter().any(|w| w.contains("missing EXIF")),
            "warnings: {:?}",
            analysis.warnings
        );
    }

    #[test]
    fn normalize_capture_time_accepts_exif_style_timestamp() {
        let mut issues = Vec::new();
        let actual = normalize_capture_time(
            Path::new("capture.jpg"),
            "capture_time",
            "2026:03:08 10:11:12",
            MetadataValueSource::Exif,
            &mut issues,
        );
        assert_eq!(actual.as_deref(), Some("2026-03-08T10:11:12"));
        assert!(issues.is_empty());
    }

    #[test]
    fn normalize_capture_time_reports_actionable_error() {
        let mut issues = Vec::new();
        let actual = normalize_capture_time(
            Path::new("capture.jpg"),
            "capture_time",
            "bad timestamp",
            MetadataValueSource::Exif,
            &mut issues,
        );
        assert!(actual.is_none());
        assert_eq!(issues.len(), 1);
        assert!(issues[0].message.contains("capture.jpg"));
        assert_eq!(issues[0].field, "capture_time");
    }

    #[test]
    fn derive_35mm_equivalent_uses_sensor_size() {
        let mut summary = ExifSummary {
            focal_length_mm: Some(25.0),
            sensor_width_mm: Some(17.3),
            sensor_height_mm: Some(13.0),
            ..Default::default()
        };
        derive_35mm_equivalent_from_sensor(&mut summary);
        assert!(summary.focal_length_35mm.unwrap() > 45.0);
        assert!(summary.fov_horiz_deg_35mm.unwrap() > 35.0);
    }

    #[test]
    fn normalize_capture_time_folds_exif_offset_time_original_to_utc() {
        let mut issues = Vec::new();
        let actual = normalize_capture_time_with_optional_offset(
            Path::new("capture.jpg"),
            "capture_time",
            "2026:03:08 10:11:12",
            Some("+02:00"),
            None,
            MetadataValueSource::Exif,
            &mut issues,
        );
        assert_eq!(actual.as_deref(), Some("2026-03-08T08:11:12Z"));
        assert!(issues.is_empty(), "issues: {issues:?}");
    }

    #[test]
    fn normalize_capture_time_offset_validation_is_explicit_and_falls_back() {
        let mut issues = Vec::new();
        let actual = normalize_capture_time_with_optional_offset(
            Path::new("capture.jpg"),
            "capture_time",
            "2026:03:08 10:11:12",
            Some("bad"),
            None,
            MetadataValueSource::Exif,
            &mut issues,
        );
        // Falls back to the naive timestamp.
        assert_eq!(actual.as_deref(), Some("2026-03-08T10:11:12"));
        assert!(
            issues
                .iter()
                .any(|i| i.field.contains("capture_time_offset")),
            "issues: {issues:?}"
        );
    }

    /// Minimal little-endian TIFF whose IFD0 links a GPS sub-IFD carrying
    /// GPSImgDirectionRef (ASCII) + GPSImgDirection (RATIONAL).
    fn make_tiff_with_gps_direction(dir_ref: Option<&str>, num: u32, den: u32) -> Vec<u8> {
        let header_len = 8usize;
        let ifd0_len = 2 + 2 * 12 + 4;
        let gps_ifd_offset = header_len + ifd0_len;
        let gps_ifd_len = 2 + 2 * 12 + 4;
        let ref_offset = gps_ifd_offset + gps_ifd_len;
        let rational_offset = ref_offset + 4; // "T\0" padded to a 4-byte slot

        let mut out = Vec::new();
        out.extend_from_slice(b"II");
        out.extend_from_slice(&42u16.to_le_bytes());
        out.extend_from_slice(&(header_len as u32).to_le_bytes());
        // IFD0: ImageWidth (SHORT, inline) + GPSInfo (LONG -> GPS IFD offset).
        out.extend_from_slice(&2u16.to_le_bytes());
        for (tag, typ, count, value) in [
            (0x0100u16, 3u16, 1u32, 2u32),
            (0x8825, 4, 1, gps_ifd_offset as u32),
        ] {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&typ.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(out.len(), gps_ifd_offset);
        // GPS IFD: GPSImgDirectionRef (ASCII, inline) + GPSImgDirection
        // (RATIONAL, out-of-line).
        out.extend_from_slice(&2u16.to_le_bytes());
        let ref_bytes: &[u8] = match dir_ref {
            Some(r) => r.as_bytes(),
            None => b"T",
        };
        out.extend_from_slice(&0x10u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&((ref_bytes.len() + 1) as u32).to_le_bytes());
        let mut inline = [0u8; 4];
        inline[..ref_bytes.len()].copy_from_slice(ref_bytes);
        out.extend_from_slice(&inline);
        out.extend_from_slice(&0x11u16.to_le_bytes());
        out.extend_from_slice(&5u16.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(rational_offset as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(out.len(), ref_offset);
        out.extend_from_slice(&[b'T', 0, 0, 0]);
        assert_eq!(out.len(), rational_offset);
        out.extend_from_slice(&num.to_le_bytes());
        out.extend_from_slice(&den.to_le_bytes());
        out
    }

    #[test]
    fn read_exif_summary_surfaces_gps_img_direction_as_compass_pose() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("compass.tif");
        // 271.5 degrees true north.
        std::fs::write(&path, make_tiff_with_gps_direction(Some("T"), 543, 2)).unwrap();

        let summary = read_exif_summary(&path).unwrap().unwrap();
        let pose = summary
            .capture_pose
            .expect("compass pose should be surfaced");
        assert_eq!(pose.yaw_deg, Some(-88.5));
        assert_eq!(pose.pitch_deg, None);
        assert_eq!(pose.roll_deg, None);
        assert_eq!(pose.source_kind, CapturePoseSourceKind::Compass);
        assert_eq!(pose.confidence, 0.55);
        assert_eq!(
            pose.tags_used,
            vec![
                "exif-gps:GPSImgDirection".to_string(),
                "exif-gps:GPSImgDirectionRef=T".to_string()
            ]
        );
        assert_eq!(summary.provenance.capture_pose, MetadataValueSource::Exif);
    }

    #[test]
    fn read_exif_summary_records_magnetic_gps_direction_ref_as_declared() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("compass-mag.tif");
        // 10 degrees magnetic north: recorded as declared, no declination.
        std::fs::write(&path, make_tiff_with_gps_direction(Some("M"), 10, 1)).unwrap();

        let summary = read_exif_summary(&path).unwrap().unwrap();
        let pose = summary
            .capture_pose
            .expect("compass pose should be surfaced");
        assert_eq!(pose.yaw_deg, Some(10.0));
        assert!(pose
            .tags_used
            .contains(&"exif-gps:GPSImgDirectionRef=M".to_string()));
    }

    #[test]
    fn read_exif_summary_wraps_gps_direction_at_pm180() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("compass-wrap.tif");
        // 350 degrees wraps to -10; exactly 180 stays +180.
        std::fs::write(&path, make_tiff_with_gps_direction(Some("T"), 350, 1)).unwrap();
        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert_eq!(summary.capture_pose.unwrap().yaw_deg, Some(-10.0));

        let path = dir.path().join("compass-180.tif");
        std::fs::write(&path, make_tiff_with_gps_direction(Some("T"), 180, 1)).unwrap();
        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert_eq!(summary.capture_pose.unwrap().yaw_deg, Some(180.0));
    }

    #[test]
    fn read_exif_summary_skips_malformed_gps_direction() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("compass-broken.tif");
        // den == 0 -> non-finite -> skipped with an explicit issue.
        std::fs::write(&path, make_tiff_with_gps_direction(Some("T"), 1, 0)).unwrap();

        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert!(summary.capture_pose.is_none());
        assert!(
            summary
                .issues
                .iter()
                .any(|issue| issue.field == "capture_pose.yaw_deg"),
            "issues: {:?}",
            summary.issues
        );
    }

    #[test]
    fn read_exif_summary_no_gps_direction_no_capture_pose() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plain.tif");
        // ImageWidth (SHORT, inline) only: no GPS metadata at all.
        std::fs::write(
            &path,
            make_tiff_with_as_shot_neutral([(0x0100, 3, 1, 2)], [(0, 0), (0, 0), (0, 0)]),
        )
        .unwrap();

        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert!(summary.capture_pose.is_none());
        assert_eq!(
            summary.provenance.capture_pose,
            MetadataValueSource::Missing
        );
    }

    // ------------------------------------------------------------------
    // Apple maker-note AccelerationVector capture-pose tests (see the module
    // docs for the conventions and the public references they are derived
    // from).
    // ------------------------------------------------------------------

    fn write_u16_le(value: u16, little_endian: bool) -> [u8; 2] {
        if little_endian {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        }
    }

    fn write_u32_le(value: u32, little_endian: bool) -> [u8; 4] {
        if little_endian {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        }
    }

    fn write_i32_le(value: i32, little_endian: bool) -> [u8; 4] {
        if little_endian {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        }
    }

    /// Minimal Apple maker-note blob: "Apple iOS\0" header, 4 skipped bytes,
    /// then an IFD (parent byte order) with an optional AccelerationVector
    /// (SRational64s x3, out-of-line) and ImageCaptureType (int32s, inline).
    fn make_apple_maker_note_blob(
        little_endian: bool,
        acceleration: Option<[(i32, i32); 3]>,
        image_capture_type: Option<i32>,
    ) -> Vec<u8> {
        let header_len = 14usize;
        let entry_count =
            usize::from(acceleration.is_some()) + usize::from(image_capture_type.is_some());
        let ifd_len = 2 + entry_count * 12 + 4;
        let accel_offset = header_len + ifd_len;

        let mut entries: Vec<(u16, u16, u32, [u8; 4])> = Vec::new();
        if acceleration.is_some() {
            entries.push((
                APPLE_TAG_ACCELERATION_VECTOR,
                10,
                3,
                write_u32_le(accel_offset as u32, little_endian),
            ));
        }
        if let Some(capture_type) = image_capture_type {
            entries.push((
                APPLE_TAG_IMAGE_CAPTURE_TYPE,
                9,
                1,
                write_i32_le(capture_type, little_endian),
            ));
        }

        let mut blob = Vec::new();
        blob.extend_from_slice(APPLE_MAKER_NOTE_HEADER);
        blob.extend_from_slice(&[0x00, 0x01, 0x00, 0x0B]); // version/padding, skipped
        blob.extend_from_slice(&write_u16_le(entries.len() as u16, little_endian));
        for (tag, typ, count, value) in &entries {
            blob.extend_from_slice(&write_u16_le(*tag, little_endian));
            blob.extend_from_slice(&write_u16_le(*typ, little_endian));
            blob.extend_from_slice(&write_u32_le(*count, little_endian));
            blob.extend_from_slice(value);
        }
        blob.extend_from_slice(&write_u32_le(0, little_endian)); // next-IFD offset
        assert_eq!(blob.len(), accel_offset);
        if let Some(acceleration) = acceleration {
            for (num, den) in acceleration {
                blob.extend_from_slice(&write_i32_le(num, little_endian));
                blob.extend_from_slice(&write_i32_le(den, little_endian));
            }
        }
        blob
    }

    /// Minimal TIFF (chosen byte order) whose IFD0 optionally carries pixel
    /// dimensions, Orientation and pointers to a GPS IFD
    /// (GPSImgDirectionRef/Value) and an Exif IFD holding the maker-note blob
    /// plus optional PixelXDimension/PixelYDimension values (the
    /// JPEG-realistic dimension location).
    fn make_tiff_with_apple_maker_note(
        little_endian: bool,
        dimensions: Option<(u32, u32)>,
        orientation: Option<u8>,
        gps_direction: Option<(Option<&str>, u32, u32)>,
        maker_note: Option<&[u8]>,
        exif_dimensions: Option<(u32, u32)>,
    ) -> Vec<u8> {
        let header_len = 8usize;
        let mut ifd0_entries: Vec<(u16, u16, u32, [u8; 4])> = Vec::new();
        if let Some((width, height)) = dimensions {
            ifd0_entries.push((0x0100, 4, 1, write_u32_le(width, little_endian)));
            ifd0_entries.push((0x0101, 4, 1, write_u32_le(height, little_endian)));
        }
        if let Some(orientation) = orientation {
            let mut value = [0u8; 4];
            value[..2].copy_from_slice(&write_u16_le(orientation as u16, little_endian));
            ifd0_entries.push((0x0112, 3, 1, value));
        }
        let pointer_entries =
            usize::from(maker_note.is_some()) + usize::from(gps_direction.is_some());

        // Lay out all IFDs and payloads first (the entry count includes the
        // pointer entries), then build the entries with the final offsets.
        let ifd0_len = 2 + (ifd0_entries.len() + pointer_entries) * 12 + 4;
        let mut cursor = header_len + ifd0_len;
        let exif_ifd_offset = maker_note.map(|_| cursor);
        if maker_note.is_some() {
            cursor += 2 + (1 + 2 * usize::from(exif_dimensions.is_some())) * 12 + 4;
        }
        let gps_ifd_offset = gps_direction.map(|_| cursor);
        if gps_direction.is_some() {
            cursor += 2 + 2 * 12 + 4;
        }
        let rational_offset = gps_direction.map(|_| cursor + 4); // after the "T\0" pad slot
        if gps_direction.is_some() {
            cursor += 12;
        }
        let blob_offset = maker_note.map(|_| cursor);

        if maker_note.is_some() {
            ifd0_entries.push((
                0x8769,
                4,
                1,
                write_u32_le(exif_ifd_offset.unwrap() as u32, little_endian),
            ));
        }
        if gps_direction.is_some() {
            ifd0_entries.push((
                0x8825,
                4,
                1,
                write_u32_le(gps_ifd_offset.unwrap() as u32, little_endian),
            ));
        }

        let mut out = Vec::new();
        out.extend_from_slice(if little_endian { b"II" } else { b"MM" });
        out.extend_from_slice(&write_u16_le(42, little_endian));
        out.extend_from_slice(&write_u32_le(header_len as u32, little_endian));

        out.extend_from_slice(&write_u16_le(ifd0_entries.len() as u16, little_endian));
        for (tag, typ, count, value) in &ifd0_entries {
            out.extend_from_slice(&write_u16_le(*tag, little_endian));
            out.extend_from_slice(&write_u16_le(*typ, little_endian));
            out.extend_from_slice(&write_u32_le(*count, little_endian));
            out.extend_from_slice(value);
        }
        out.extend_from_slice(&write_u32_le(0, little_endian));
        assert_eq!(out.len(), header_len + ifd0_len);

        if let Some(blob) = maker_note {
            out.extend_from_slice(&write_u16_le(
                1 + 2 * u16::from(exif_dimensions.is_some()),
                little_endian,
            ));
            out.extend_from_slice(&write_u16_le(0x927c, little_endian));
            out.extend_from_slice(&write_u16_le(7, little_endian)); // UNDEFINED
            out.extend_from_slice(&write_u32_le(blob.len() as u32, little_endian));
            out.extend_from_slice(&write_u32_le(blob_offset.unwrap() as u32, little_endian));
            if let Some((width, height)) = exif_dimensions {
                // PixelXDimension/PixelYDimension (LONG), ascending tag order.
                out.extend_from_slice(&write_u16_le(0xa002, little_endian));
                out.extend_from_slice(&write_u16_le(4, little_endian));
                out.extend_from_slice(&write_u32_le(1, little_endian));
                out.extend_from_slice(&write_u32_le(width, little_endian));
                out.extend_from_slice(&write_u16_le(0xa003, little_endian));
                out.extend_from_slice(&write_u16_le(4, little_endian));
                out.extend_from_slice(&write_u32_le(1, little_endian));
                out.extend_from_slice(&write_u32_le(height, little_endian));
            }
            out.extend_from_slice(&write_u32_le(0, little_endian));
            assert_eq!(
                out.len(),
                exif_ifd_offset.unwrap()
                    + 2
                    + (1 + 2 * usize::from(exif_dimensions.is_some())) * 12
                    + 4
            );
        }

        if let Some((dir_ref, num, den)) = gps_direction {
            out.extend_from_slice(&write_u16_le(2, little_endian));
            let ref_bytes: &[u8] = match dir_ref {
                Some(r) => r.as_bytes(),
                None => b"T",
            };
            out.extend_from_slice(&write_u16_le(0x0010, little_endian));
            out.extend_from_slice(&write_u16_le(2, little_endian)); // ASCII
            out.extend_from_slice(&write_u32_le((ref_bytes.len() + 1) as u32, little_endian));
            let mut inline = [0u8; 4];
            inline[..ref_bytes.len()].copy_from_slice(ref_bytes);
            out.extend_from_slice(&inline);
            out.extend_from_slice(&write_u16_le(0x0011, little_endian));
            out.extend_from_slice(&write_u16_le(5, little_endian)); // RATIONAL
            out.extend_from_slice(&write_u32_le(1, little_endian));
            out.extend_from_slice(&write_u32_le(
                rational_offset.unwrap() as u32,
                little_endian,
            ));
            out.extend_from_slice(&write_u32_le(0, little_endian));
            out.extend_from_slice(&[b'T', 0, 0, 0]);
            out.extend_from_slice(&write_u32_le(num, little_endian));
            out.extend_from_slice(&write_u32_le(den, little_endian));
        }

        if let Some(blob) = maker_note {
            assert_eq!(out.len(), blob_offset.unwrap());
            out.extend_from_slice(blob);
        }
        out
    }

    fn apple_acceleration_tif(
        little_endian: bool,
        acceleration: Option<[(i32, i32); 3]>,
        image_capture_type: Option<i32>,
        dimensions: Option<(u32, u32)>,
        orientation: Option<u8>,
    ) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(if little_endian {
            "apple-le.tif"
        } else {
            "apple-be.tif"
        });
        let blob = make_apple_maker_note_blob(little_endian, acceleration, image_capture_type);
        std::fs::write(
            &path,
            make_tiff_with_apple_maker_note(
                little_endian,
                dimensions,
                orientation,
                None,
                Some(&blob),
                None,
            ),
        )
        .unwrap();
        (dir, path)
    }

    #[test]
    fn apple_acceleration_to_tilt_decomposition_cases() {
        // Portrait mapping (up = -Y, right = -X device axes).
        let (up, right) = apple_panorama_display_axes();
        // Identity: phone upright portrait, level horizon -> no tilt.
        assert_eq!(
            apple_acceleration_to_tilt_deg([0.0, -1.0, 0.0], up, right),
            Some((0.0, 0.0))
        );
        // 45-degree counterclockwise roll (phone top tips left; world-up
        // leans toward phone-right = -X): positive roll per the solver
        // convention (camera-up toward world -X).
        let sqrt_half = (0.5f64).sqrt();
        let (pitch, roll) =
            apple_acceleration_to_tilt_deg([-sqrt_half, -sqrt_half, 0.0], up, right).unwrap();
        assert!(pitch.abs() < 1e-9);
        assert!((roll - 45.0).abs() < 1e-9);
        // Nadir (camera straight down, phone screen up): depression +90.
        assert_eq!(
            apple_acceleration_to_tilt_deg([0.0, 0.0, -1.0], up, right),
            Some((90.0, 0.0))
        );
        // Zenith (camera straight up, phone screen down): depression -90.
        assert_eq!(
            apple_acceleration_to_tilt_deg([0.0, 0.0, 1.0], up, right),
            Some((-90.0, 0.0))
        );
        // Non-unit input is normalized.
        assert_eq!(
            apple_acceleration_to_tilt_deg([0.0, -1.5, 0.0], up, right),
            Some((0.0, 0.0))
        );
        // Rejects vanishing, non-finite and unscaled vectors.
        assert_eq!(
            apple_acceleration_to_tilt_deg([0.0, 0.0, 0.0], up, right),
            None
        );
        assert_eq!(
            apple_acceleration_to_tilt_deg([f64::NAN, 0.0, -1.0], up, right),
            None
        );
        assert_eq!(
            apple_acceleration_to_tilt_deg([3.0, 0.0, 0.0], up, right),
            None
        );
    }

    #[test]
    fn apple_display_axes_cover_rear_camera_orientations() {
        // Native landscape (phone top left): image up = phone right (-X).
        assert_eq!(
            apple_display_axes_for_orientation(1),
            Some(([-1.0, 0.0], [0.0, 1.0]))
        );
        // Portrait (phone top up): image up = phone top (-Y).
        assert_eq!(
            apple_display_axes_for_orientation(6),
            Some(([0.0, -1.0], [-1.0, 0.0]))
        );
        // 180-rotated variants.
        assert_eq!(
            apple_display_axes_for_orientation(3),
            Some(([1.0, 0.0], [0.0, -1.0]))
        );
        assert_eq!(
            apple_display_axes_for_orientation(8),
            Some(([0.0, 1.0], [1.0, 0.0]))
        );
        // Mirrored (front-camera) variants have no rear-camera mapping.
        for orientation in [2u8, 4, 5, 7] {
            assert_eq!(apple_display_axes_for_orientation(orientation), None);
        }
    }

    #[test]
    fn read_exif_summary_surfaces_apple_acceleration_as_tilt_pose() {
        // Portrait-held panorama (ImageCaptureType 6), level horizon:
        // accel = <0, -1, 0> world-up in device coords.
        let (_dir, path) =
            apple_acceleration_tif(false, Some([(0, 1), (-1, 1), (0, 1)]), Some(6), None, None);
        let summary = read_exif_summary(&path).unwrap().unwrap();
        let pose = summary
            .capture_pose
            .expect("Apple acceleration pose should be surfaced");
        assert_eq!(pose.yaw_deg, None);
        assert_eq!(pose.pitch_deg, Some(0.0));
        assert_eq!(pose.roll_deg, Some(0.0));
        assert_eq!(pose.source_kind, CapturePoseSourceKind::PhoneImu);
        assert_eq!(pose.confidence, 0.75);
        assert_eq!(
            pose.tags_used,
            vec![
                "apple-mn:AccelerationVector".to_string(),
                "apple-mn:ImageCaptureType=6".to_string()
            ]
        );
        assert_eq!(summary.provenance.capture_pose, MetadataValueSource::Exif);
    }

    #[test]
    fn read_exif_summary_apple_acceleration_uses_orientation_mapping() {
        // Same gravity vector without the Panorama capture type: the stored
        // orientation now decides the display axes. Orientation 1 (native
        // landscape readout) maps a portrait-gravity vector to a 90-degree
        // roll; orientation 6 maps it to level.
        for (orientation, expected_roll) in [(1u8, -90.0), (6u8, 0.0), (3u8, 90.0)] {
            let (_dir, path) = apple_acceleration_tif(
                false,
                Some([(0, 1), (-1, 1), (0, 1)]),
                None,
                None,
                Some(orientation),
            );
            let summary = read_exif_summary(&path).unwrap().unwrap();
            let pose = summary.capture_pose.expect("accel pose expected");
            assert_eq!(pose.pitch_deg, Some(0.0));
            assert_eq!(
                pose.roll_deg,
                Some(expected_roll),
                "orientation {orientation}"
            );
            assert!(pose
                .tags_used
                .contains(&format!("exif:Orientation={orientation}")));
        }
    }

    #[test]
    fn read_exif_summary_apple_panorama_dimensions_pick_the_strip_axis() {
        // Horizontal pano (wide strip): portrait mapping -> level.
        let (_dir, path) = apple_acceleration_tif(
            false,
            Some([(0, 1), (-1, 1), (0, 1)]),
            Some(6),
            Some((4096, 1024)),
            Some(1),
        );
        let summary = read_exif_summary(&path).unwrap().unwrap();
        let pose = summary.capture_pose.expect("accel pose expected");
        assert_eq!((pose.pitch_deg, pose.roll_deg), (Some(0.0), Some(0.0)));

        // Vertical pano (tall strip, landscape hold): the orientation-1
        // native mapping already points image-up at phone right (-X).
        let (_dir, path) = apple_acceleration_tif(
            false,
            Some([(0, 1), (-1, 1), (0, 1)]),
            Some(6),
            Some((1024, 4096)),
            Some(1),
        );
        let summary = read_exif_summary(&path).unwrap().unwrap();
        let pose = summary.capture_pose.expect("accel pose expected");
        assert_eq!(pose.roll_deg, Some(-90.0));
    }

    #[test]
    fn read_exif_summary_apple_panorama_dimensions_fall_back_to_exif_pixels() {
        // JPEG files (real iPhone output) do not carry ImageWidth/ImageLength
        // in IFD0; the strip-axis decision must also see the
        // PixelXDimension/PixelYDimension values in the Exif IFD. Same
        // gravity vector and Panorama capture type as the IFD0-dimensions
        // test above, with the dimensions only in the Exif IFD.
        for (dimensions, expected_roll) in [((4096u32, 1024u32), 0.0), ((1024, 4096), -90.0)] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("apple-exif-dims.tif");
            let blob = make_apple_maker_note_blob(false, Some([(0, 1), (-1, 1), (0, 1)]), Some(6));
            std::fs::write(
                &path,
                make_tiff_with_apple_maker_note(
                    false,
                    None,
                    Some(1),
                    None,
                    Some(&blob),
                    Some(dimensions),
                ),
            )
            .unwrap();

            let summary = read_exif_summary(&path).unwrap().unwrap();
            let pose = summary.capture_pose.expect("accel pose expected");
            assert_eq!(
                pose.roll_deg,
                Some(expected_roll),
                "dimensions {dimensions:?}"
            );
        }
    }

    #[test]
    fn read_exif_summary_apple_acceleration_little_endian_parent() {
        // The Apple IFD inherits the parent byte order (ExifTool ByteOrder
        // 'Unknown'); a little-endian parent must decode identically.
        let (_dir, path) =
            apple_acceleration_tif(true, Some([(0, 1), (-1, 1), (0, 1)]), Some(6), None, None);
        let summary = read_exif_summary(&path).unwrap().unwrap();
        let pose = summary.capture_pose.expect("accel pose expected");
        assert_eq!((pose.pitch_deg, pose.roll_deg), (Some(0.0), Some(0.0)));
    }

    #[test]
    fn read_exif_summary_combines_compass_yaw_with_apple_tilt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("apple-compass.tif");
        let blob = make_apple_maker_note_blob(false, Some([(0, 1), (-1, 1), (0, 1)]), Some(6));
        // 271.5 degrees true north (as in the compass-only test above).
        std::fs::write(
            &path,
            make_tiff_with_apple_maker_note(
                false,
                None,
                None,
                Some((Some("T"), 543, 2)),
                Some(&blob),
                None,
            ),
        )
        .unwrap();

        let summary = read_exif_summary(&path).unwrap().unwrap();
        let pose = summary.capture_pose.expect("combined pose expected");
        // Yaw from the compass, pitch/roll from gravity, full-pose confidence.
        assert_eq!(pose.yaw_deg, Some(-88.5));
        assert_eq!(pose.pitch_deg, Some(0.0));
        assert_eq!(pose.roll_deg, Some(0.0));
        assert_eq!(pose.source_kind, CapturePoseSourceKind::PhoneImu);
        assert_eq!(pose.confidence, 0.85);
        assert_eq!(
            pose.tags_used,
            vec![
                "apple-mn:AccelerationVector".to_string(),
                "apple-mn:ImageCaptureType=6".to_string(),
                "exif-gps:GPSImgDirection".to_string(),
                "exif-gps:GPSImgDirectionRef=T".to_string()
            ]
        );
        assert_eq!(summary.provenance.capture_pose, MetadataValueSource::Exif);
    }

    #[test]
    fn read_exif_summary_skips_malformed_apple_maker_notes() {
        // Truncated blob (no entry count).
        let (_dir, path) = {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("truncated.tif");
            let blob = APPLE_MAKER_NOTE_HEADER.to_vec();
            std::fs::write(
                &path,
                make_tiff_with_apple_maker_note(false, None, None, None, Some(&blob), None),
            )
            .unwrap();
            (dir, path)
        };
        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert!(summary.capture_pose.is_none());
        assert!(summary
            .issues
            .iter()
            .any(|issue| issue.field.contains("capture_pose.apple_maker_note")));

        // Unreasonable entry count.
        let (_dir, path) = {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("huge-count.tif");
            let mut blob = APPLE_MAKER_NOTE_HEADER.to_vec();
            blob.extend_from_slice(&[0x00, 0x01, 0x00, 0x0B]);
            blob.extend_from_slice(&60000u16.to_be_bytes());
            std::fs::write(
                &path,
                make_tiff_with_apple_maker_note(false, None, None, None, Some(&blob), None),
            )
            .unwrap();
            (dir, path)
        };
        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert!(summary.capture_pose.is_none());
        assert!(summary.issues.iter().any(|issue| issue
            .message
            .contains("unreasonable Apple maker note entry count")));

        // Zero AccelerationVector denominator.
        let (_dir, path) =
            apple_acceleration_tif(false, Some([(1, 0), (0, 1), (0, 1)]), Some(6), None, None);
        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert!(summary.capture_pose.is_none());
        assert!(summary.issues.iter().any(|issue| issue
            .message
            .contains("AccelerationVector denominator is zero")));

        // Vanishing gravity vector.
        let (_dir, path) =
            apple_acceleration_tif(false, Some([(0, 1), (0, 1), (0, 1)]), Some(6), None, None);
        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert!(summary.capture_pose.is_none());
        assert!(summary
            .issues
            .iter()
            .any(|issue| issue.message.contains("no usable gravity direction")));
    }

    #[test]
    fn read_exif_summary_apple_acceleration_needs_mappable_orientation() {
        // Mirrored (front-camera) orientation without the Panorama capture
        // type: the display-axis mapping is ambiguous, so the prior is
        // skipped with an explicit issue instead of seeding a wrong roll.
        let (_dir, path) =
            apple_acceleration_tif(false, Some([(0, 1), (-1, 1), (0, 1)]), None, None, Some(2));
        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert!(summary.capture_pose.is_none());
        assert!(summary
            .issues
            .iter()
            .any(|issue| issue.message.contains("unmappable")));
    }

    #[test]
    fn read_exif_summary_apple_blob_without_acceleration_is_silent() {
        // Apple maker notes without motion data (screenshots etc.) keep
        // today's behavior: no pose, no issues.
        let (_dir, path) = apple_acceleration_tif(false, None, Some(10), None, Some(1));
        let summary = read_exif_summary(&path).unwrap().unwrap();
        assert!(summary.capture_pose.is_none());
        assert!(summary.issues.is_empty());
    }

    #[test]
    fn read_exif_summary_ignores_non_apple_maker_notes_identically() {
        // Regression pin: a non-Apple maker note must not change anything
        // relative to a file without one (byte-identical priors).
        let compass = (Some("T"), 543u32, 2u32);
        let without = make_tiff_with_apple_maker_note(false, None, None, Some(compass), None, None);
        let garbage = b"Nikon\x00\x01\x02\x03 truncated vendor blob";
        let with =
            make_tiff_with_apple_maker_note(false, None, None, Some(compass), Some(garbage), None);

        let dir = tempfile::tempdir().unwrap();
        let without_path = dir.path().join("without.tif");
        let with_path = dir.path().join("with.tif");
        std::fs::write(&without_path, without).unwrap();
        std::fs::write(&with_path, with).unwrap();

        let without_summary = read_exif_summary(&without_path).unwrap().unwrap();
        let with_summary = read_exif_summary(&with_path).unwrap().unwrap();
        assert_eq!(without_summary.capture_pose, with_summary.capture_pose);
        assert_eq!(without_summary.issues, with_summary.issues);
        // And it is exactly the compass-only prior pinned by the tests above.
        let pose = with_summary.capture_pose.unwrap();
        assert_eq!(pose.source_kind, CapturePoseSourceKind::Compass);
        assert_eq!(pose.confidence, 0.55);
    }
}
