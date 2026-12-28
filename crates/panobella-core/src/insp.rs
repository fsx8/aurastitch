//! Insta360 `.insp` 360-photo ingest: extension acceptance, variant
//! detection, and one-shot ingest planning.
//!
//! Format findings (public vendor documentation + community file-format
//! notes, no vendor code copied):
//!
//! - `.insp` is a **JPEG container with a vendor extension**. PTGui 13.0's
//!   version history describes the 13.0 `.insp` import as reading "these
//!   files directly" because they are JPEGs whose extension used to require
//!   renaming. Community tooling confirms: renaming `.insp` → `.jpg` yields a
//!   viewable JPEG.
//! - A `.insp` still captured in 360 mode carries **both lenses**
//!   (unstitched dual-fisheye) side by side on a 2:1 canvas (e.g. X3:
//!   5952×2976, ONE X2: 6080×3040). When the camera's "In-camera stitching"
//!   option is enabled the camera writes an ordinary stitched `.jpg`
//!   equirectangular instead of `.insp` (vendor X-series file-format
//!   manual).
//! - The `.insp` file itself carries **no XMP** (vendor X6 manual: XMP is
//!   attached by Studio/app on export); EXIF (Make/Model) is present and is
//!   the only reliable rig-identity channel.
//! - Single-lens ("Me"/freeframe) mode also saves `.insp`; those files are
//!   ordinary (non-circular) photos at photo aspect ratios.
//!
//! Detection policy (deterministic, no new dependencies):
//! 1. GPano XMP present (any `GPano:` pano field) → already-stitched
//!    equirectangular, ingest as a normal image.
//! 2. Otherwise classify by canvas aspect ratio: ≈2:1 → side-by-side
//!    dual-fisheye (two circular fisheyes), ≈1:2 → stacked dual-fisheye,
//!    photo-ish ratios → single-eye capture (ingest as a normal image),
//!    anything else → unrecognized (actionable error naming what was found).
//! 3. Rig identity from EXIF Make/Model maps into the per-rig quirk table
//!    (`crate::alignment::oneshot_quirks`) whose quirks fold into the
//!    dual-fisheye split params.

use crate::alignment::dual_fisheye::DualFisheyeParams;
use crate::Error;
use std::path::Path;

/// The `.insp` file extension (case-insensitive).
pub const INSP_EXTENSION: &str = "insp";

/// True when `ext` (case-insensitive) is the `.insp` 360-photo extension.
pub fn is_insp_extension(ext: &str) -> bool {
    ext.eq_ignore_ascii_case(INSP_EXTENSION)
}

/// True when `path` has the `.insp` 360-photo extension.
pub fn is_insp_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(is_insp_extension)
}

/// Detected `.insp` content variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspImageVariant {
    /// Two circular fisheyes side by side on a ≈2:1 canvas (the standard
    /// 360-mode `.insp` still).
    DualFisheyeSideBySide,
    /// Two circular fisheyes stacked on a ≈1:2 canvas.
    DualFisheyeStacked,
    /// Already-stitched equirectangular (GPano XMP present): ingest as a
    /// normal image.
    StitchedEquirectangular,
    /// Single-eye capture at a photo aspect ratio: ingest as a normal image
    /// (the lens model is the user's concern, not the ingest's).
    SingleEye,
    /// Does not match any known `.insp` layout.
    Unrecognized,
}

/// Classification of one `.insp` file.
#[derive(Debug, Clone)]
pub struct InspImageClassification {
    pub variant: InspImageVariant,
    pub width: u32,
    pub height: u32,
    /// EXIF make (normalized), when readable.
    pub make: Option<String>,
    /// EXIF model (normalized), when readable.
    pub model: Option<String>,
    /// Recognized per-rig quirks for the EXIF-identified rig, if any.
    pub quirks: Option<&'static crate::alignment::oneshot_quirks::OneShotRigQuirks>,
    /// Human-readable detection notes (for logs/diagnostics).
    pub notes: Vec<String>,
}

impl InspImageClassification {
    /// Actionable error message for an [`InspImageVariant::Unrecognized`]
    /// classification: names what was found and what the known layouts are.
    pub fn unsupported_message(&self) -> String {
        let rig = match (self.make.as_deref(), self.model.as_deref()) {
            (Some(make), Some(model)) => format!("{make} {model}"),
            (Some(make), None) => make.to_string(),
            (None, Some(model)) => model.to_string(),
            (None, None) => "unknown camera".to_string(),
        };
        format!(
            "unsupported .insp layout: {}x{} ({rig}) does not match any known Insta360 .insp geometry (expected ~2:1 side-by-side dual-fisheye, ~1:2 stacked dual-fisheye, or a GPano-tagged stitched equirectangular); if this is a stitched or single-lens photo, export it as JPG from Insta360 Studio and add that instead",
            self.width, self.height
        )
    }
}

/// Aspect-ratio bands for variant detection (width / height).
///
/// - ≈2:1 (±5%): side-by-side dual-fisheye (Insta360 .insp stills are exactly
///   2:1: 5952×2976, 6080×3040).
/// - ≈1:2 (±5%): stacked dual-fisheye.
/// - (0.53, 1.9): single-eye photo capture (covers 1:1, 4:3, 3:2, 9:16
///   portrait).
const SIDEBYSIDE_RATIO: std::ops::RangeInclusive<f64> = 1.9..=2.1;
const STACKED_RATIO: std::ops::RangeInclusive<f64> = 1.0 / 2.1..=1.0 / 1.9;
const SINGLE_EYE_RATIO: std::ops::Range<f64> = (1.0 / 1.9)..1.9;

/// Classify one `.insp` file from its JPEG structure + EXIF/XMP metadata.
///
/// Fails with the standard read/decode errors when the file cannot be read
/// or its dimensions cannot be determined; metadata problems (unreadable
/// EXIF, corrupt XMP) degrade to "no metadata" rather than failing — the
/// geometry classes above do not require EXIF.
pub fn classify_insp_image(path: &Path) -> Result<InspImageClassification, Error> {
    let (width, height) = crate::input::load_image_dimensions(path)?;
    let (make, model, gpano_present, mut notes) = insp_metadata(path)?;
    let quirks =
        crate::alignment::oneshot_quirks::quirks_for_rig(make.as_deref(), model.as_deref());

    // Vendor docs: an un-stitched .insp carries no XMP; a GPano packet means
    // the file was stitched (Studio export / in-camera stitch renamed to
    // .insp) and should be ingested as an equirect.
    let variant = if gpano_present {
        notes.push("GPano XMP present: treating as a stitched equirectangular".to_string());
        InspImageVariant::StitchedEquirectangular
    } else {
        let ratio = width as f64 / height as f64;
        if SIDEBYSIDE_RATIO.contains(&ratio) {
            InspImageVariant::DualFisheyeSideBySide
        } else if STACKED_RATIO.contains(&ratio) {
            InspImageVariant::DualFisheyeStacked
        } else if SINGLE_EYE_RATIO.contains(&ratio) {
            InspImageVariant::SingleEye
        } else {
            InspImageVariant::Unrecognized
        }
    };
    if let Some(quirks) = quirks {
        notes.push(format!(
            "recognized rig {} (quirks from: {})",
            quirks.rig_id, quirks.provenance
        ));
    }

    Ok(InspImageClassification {
        variant,
        width,
        height,
        make,
        model,
        quirks,
        notes,
    })
}

/// What a one-shot/dual-fisheye ingest flow should do with one source file.
#[derive(Debug, Clone)]
pub enum InspIngestDecision {
    /// Split the file into front/back fisheye eyes with these
    /// quirk-adjusted params (crops match the detected layout).
    SplitDualFisheye(DualFisheyeParams),
    /// Ingest the file unchanged as a normal source image.
    PassThrough { reason: &'static str },
}

/// Decide how the dual-fisheye/one-shot ingest flows should handle one
/// `.insp` source, given the user-selected base params.
///
/// Unrecognized layouts raise the actionable "unsupported .insp layout"
/// error instead of guessing.
pub fn plan_insp_ingest(
    path: &Path,
    base_params: &DualFisheyeParams,
) -> Result<InspIngestDecision, Error> {
    let classification = classify_insp_image(path)?;
    let decision = match classification.variant {
        InspImageVariant::DualFisheyeSideBySide | InspImageVariant::DualFisheyeStacked => {
            InspIngestDecision::SplitDualFisheye(dual_fisheye_params_for_classification(
                base_params,
                &classification,
            ))
        }
        InspImageVariant::StitchedEquirectangular => InspIngestDecision::PassThrough {
            reason: "already-stitched equirectangular (GPano XMP)",
        },
        InspImageVariant::SingleEye => InspIngestDecision::PassThrough {
            reason: "single-eye capture",
        },
        InspImageVariant::Unrecognized => {
            return Err(unsupported_insp_error(path, &classification));
        }
    };
    Ok(decision)
}

/// Build dual-fisheye split params for a classified `.insp` file.
///
/// The detected canvas layout wins over the base params' crops (it is
/// measured from the file, not guessed); recognized rig quirks fold in last
/// so file-derived quirks override preset defaults.
pub fn dual_fisheye_params_for_classification(
    base_params: &DualFisheyeParams,
    classification: &InspImageClassification,
) -> DualFisheyeParams {
    let mut params = base_params.clone();
    match classification.variant {
        InspImageVariant::DualFisheyeSideBySide => {
            params.front_crop = Some([0.0, 0.0, 0.5, 1.0]);
            params.back_crop = Some([0.5, 0.0, 0.5, 1.0]);
        }
        InspImageVariant::DualFisheyeStacked => {
            params.front_crop = Some([0.0, 0.0, 1.0, 0.5]);
            params.back_crop = Some([0.0, 0.5, 1.0, 0.5]);
        }
        _ => {}
    }
    if let Some(quirks) = classification.quirks {
        crate::alignment::oneshot_quirks::apply_quirks_to_dual_fisheye_params(&mut params, quirks);
    }
    params
}

/// The actionable error for an unrecognized `.insp` layout.
pub fn unsupported_insp_error(path: &Path, classification: &InspImageClassification) -> Error {
    Error::DecodeImage {
        path: path.to_path_buf(),
        source: image::ImageError::Decoding(image::error::DecodingError::new(
            image::error::ImageFormatHint::Unknown,
            classification.unsupported_message(),
        )),
    }
}

/// Read the `.insp` metadata channels used for classification:
/// normalized EXIF make/model, whether a GPano XMP packet is present, and
/// detection notes. Metadata failures degrade to "absent" (the geometry
/// classification does not depend on them).
#[allow(clippy::type_complexity)] // single internal return shape; a struct would outgrow its use
fn insp_metadata(
    path: &Path,
) -> Result<(Option<String>, Option<String>, bool, Vec<String>), Error> {
    let mut notes = Vec::new();
    let (summary, _lens_profile) = crate::input::summarize_input_metadata(path)?;
    let Some(summary) = summary else {
        return Ok((None, None, false, notes));
    };
    // kamadak's display_value() wraps ASCII fields in double quotes; strip
    // them so rig identity matches the quirk table cleanly.
    let make = strip_exif_display_quotes(summary.make_name);
    let model = strip_exif_display_quotes(summary.model_name);
    if make.is_some() || model.is_some() {
        notes.push(format!("EXIF rig identity: make={make:?} model={model:?}"));
    }
    // Provenance note when the identity came from XMP rather than EXIF.
    if summary.provenance.model_name == crate::exif::MetadataValueSource::Xmp {
        notes.push("rig identity came from XMP, not EXIF".to_string());
    }
    let gpano_present = summary.pano.is_some();
    Ok((make, model, gpano_present, notes))
}

/// Strip the surrounding double quotes kamadak's display formatting adds to
/// ASCII EXIF values (`"Insta360"` → `Insta360`).
fn strip_exif_display_quotes(value: Option<String>) -> Option<String> {
    let value = value?;
    let trimmed = value.trim();
    let stripped = trimmed
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(trimmed)
        .trim();
    (!stripped.is_empty()).then(|| stripped.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn write_jpeg(path: &Path, width: u32, height: u32) {
        let img = ImageBuffer::from_fn(width, height, |x, y| {
            Rgb([
                ((x * 7 + y * 13) % 256) as u8,
                (x % 256) as u8,
                (y % 256) as u8,
            ])
        });
        image::DynamicImage::ImageRgb8(img)
            .save_with_format(path, image::ImageFormat::Jpeg)
            .unwrap();
    }

    fn classify_tmp(name: &str, width: u32, height: u32) -> InspImageClassification {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        write_jpeg(&path, width, height);
        classify_insp_image(&path).unwrap()
    }

    #[test]
    fn insp_extension_detection_is_case_insensitive() {
        assert!(is_insp_extension("insp"));
        assert!(is_insp_extension("INSP"));
        assert!(is_insp_extension("Insp"));
        assert!(!is_insp_extension("jpg"));
        assert!(!is_insp_extension("insv"));
        assert!(is_insp_path(Path::new("/x/cam/IMG_0001.insp")));
        assert!(is_insp_path(Path::new("/x/cam/IMG_0001.INSP")));
        assert!(!is_insp_path(Path::new("/x/cam/IMG_0001.jpg")));
        assert!(!is_insp_path(Path::new("/x/cam/no-extension")));
    }

    #[test]
    fn classify_detects_side_by_side_dual_fisheye() {
        // Insta360 stills are exactly 2:1 (5952x2976 class).
        let c = classify_tmp("x3.insp", 5952, 2976);
        assert_eq!(c.variant, InspImageVariant::DualFisheyeSideBySide);
        assert!(c.quirks.is_none(), "no EXIF = no rig quirks");
        let c = classify_tmp("one_x2.insp", 6080, 3040);
        assert_eq!(c.variant, InspImageVariant::DualFisheyeSideBySide);
    }

    #[test]
    fn classify_detects_stacked_dual_fisheye() {
        let c = classify_tmp("stacked.insp", 2976, 5952);
        assert_eq!(c.variant, InspImageVariant::DualFisheyeStacked);
    }

    #[test]
    fn classify_detects_single_eye_photo_ratios() {
        for (w, h) in [(3056, 3056), (4000, 3000), (3000, 4000), (1920, 1080)] {
            let c = classify_tmp("single.insp", w, h);
            assert_eq!(c.variant, InspImageVariant::SingleEye, "{w}x{h}");
        }
    }

    #[test]
    fn classify_reports_unrecognized_layouts() {
        let c = classify_tmp("strip.insp", 7200, 1200); // 6:1
        assert_eq!(c.variant, InspImageVariant::Unrecognized);
        let msg = c.unsupported_message();
        assert!(msg.contains("7200x1200"), "{msg}");
        assert!(msg.contains("side-by-side"), "{msg}");
        assert!(msg.contains("Insta360 Studio"), "{msg}");
    }

    /// GPano XMP wins over the 2:1 geometry: a stitched equirect renamed to
    /// `.insp` must ingest as a normal image, not be split.
    #[test]
    fn classify_prefers_gpano_stitched_over_dual_fisheye_geometry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stitched.insp");
        write_jpeg(&path, 200, 100);
        let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:GPano="http://ns.google.com/photos/1.0/panorama/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description GPano:ProjectionType="equirectangular" GPano:FullPanoWidthPixels="200" GPano:FullPanoHeightPixels="100"/></rdf:RDF></x:xmpmeta>"#;
        let bytes = std::fs::read(&path).unwrap();
        let with_xmp = crate::export::metadata::jpeg_insert_xmp_app1(&bytes, packet).unwrap();
        std::fs::write(&path, with_xmp).unwrap();

        let c = classify_insp_image(&path).unwrap();
        assert_eq!(c.variant, InspImageVariant::StitchedEquirectangular);
        assert!(c
            .notes
            .iter()
            .any(|note| note.contains("GPano XMP present")));

        // The ingest plan passes it through as a normal image.
        let decision = plan_insp_ingest(&path, &DualFisheyeParams::default()).unwrap();
        match decision {
            InspIngestDecision::PassThrough { reason } => {
                assert!(reason.contains("equirect"), "{reason}");
            }
            other => panic!("expected pass-through, got {other:?}"),
        }
    }

    /// A 2:1 `.insp` without GPano plans a side-by-side split with the
    /// side-by-side crops (base crops overridden by the detected layout).
    #[test]
    fn plan_splits_side_by_side_geometry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dual.insp");
        write_jpeg(&path, 200, 100);

        let base = DualFisheyeParams {
            front_crop: Some([0.1, 0.0, 0.4, 1.0]), // stale preset crops
            back_crop: Some([0.6, 0.0, 0.4, 1.0]),
            output_size: Some((1024, 1024)),
            ..DualFisheyeParams::default()
        };
        match plan_insp_ingest(&path, &base).unwrap() {
            InspIngestDecision::SplitDualFisheye(params) => {
                assert_eq!(params.front_crop, Some([0.0, 0.0, 0.5, 1.0]));
                assert_eq!(params.back_crop, Some([0.5, 0.0, 0.5, 1.0]));
                assert_eq!(params.output_size, Some((1024, 1024)));
                assert!(!params.rotate_180);
            }
            other => panic!("expected split, got {other:?}"),
        }
    }

    /// A stacked 1:2 `.insp` plans top/bottom-half crops.
    #[test]
    fn plan_splits_stacked_geometry_with_top_bottom_crops() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stacked.insp");
        write_jpeg(&path, 100, 200);
        match plan_insp_ingest(&path, &DualFisheyeParams::default()).unwrap() {
            InspIngestDecision::SplitDualFisheye(params) => {
                assert_eq!(params.front_crop, Some([0.0, 0.0, 1.0, 0.5]));
                assert_eq!(params.back_crop, Some([0.0, 0.5, 1.0, 0.5]));
            }
            other => panic!("expected split, got {other:?}"),
        }
    }

    /// A single-eye `.insp` passes through (normal image ingest).
    #[test]
    fn plan_passes_single_eye_through() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("single.insp");
        write_jpeg(&path, 100, 100);
        match plan_insp_ingest(&path, &DualFisheyeParams::default()).unwrap() {
            InspIngestDecision::PassThrough { reason } => {
                assert!(reason.contains("single-eye"), "{reason}");
            }
            other => panic!("expected pass-through, got {other:?}"),
        }
    }

    /// An unrecognized layout raises the actionable unsupported-layout error
    /// (the message lives on the decode error source, like the other
    /// actionable ingest errors).
    #[test]
    fn plan_errors_on_unrecognized_layout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("weird.insp");
        write_jpeg(&path, 7200, 1200);
        let err = plan_insp_ingest(&path, &DualFisheyeParams::default()).unwrap_err();
        let detail = match err {
            Error::DecodeImage { source, .. } => source.to_string(),
            other => other.to_string(),
        };
        assert!(detail.contains("unsupported .insp layout"), "{detail}");
        assert!(detail.contains("7200x1200"), "{detail}");
    }

    /// Recognized rig quirks fold into the planned params (Insta360
    /// X3/X4/X5: second eye centered on import).
    #[test]
    fn plan_applies_rig_quirks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x4.insp");
        write_jpeg(&path, 200, 100);
        // Inject EXIF Make/Model via a minimal EXIF APP1 segment so the rig
        // resolves in the quirk table.
        let bytes = std::fs::read(&path).unwrap();
        let with_exif = test_support::jpeg_with_exif_make_model(&bytes, "Insta360", "X4");
        std::fs::write(&path, with_exif).unwrap();

        let classification = classify_insp_image(&path).unwrap();
        assert_eq!(
            classification.variant,
            InspImageVariant::DualFisheyeSideBySide
        );
        assert_eq!(classification.make.as_deref(), Some("Insta360"));
        assert_eq!(classification.model.as_deref(), Some("X4"));
        let quirks = classification
            .quirks
            .expect("X4 must match the quirk table");
        assert_eq!(quirks.rig_id, "insta360_x3_x4_x5");
        assert!(classification
            .notes
            .iter()
            .any(|note| note.contains("insta360_x3_x4_x5")));

        let params = match plan_insp_ingest(&path, &DualFisheyeParams::default()).unwrap() {
            InspIngestDecision::SplitDualFisheye(params) => params,
            other => panic!("expected split, got {other:?}"),
        };
        // Second fisheye at the panorama center.
        assert_eq!(params.front_yaw_offset_deg, 180.0);
        assert_eq!(params.back_yaw_offset_deg, 0.0);
    }

    /// Test-only byte builders shared by insp classification tests.
    mod test_support {
        /// Append a minimal EXIF APP1 segment (little-endian TIFF IFD0 with
        /// Make/Model ASCII tags) after the JPEG SOI marker. Honors the TIFF
        /// inline-value rule: values of up to 4 bytes are stored inside the
        /// IFD entry, longer values out-of-line after the IFD.
        pub fn jpeg_with_exif_make_model(jpeg: &[u8], make: &str, model: &str) -> Vec<u8> {
            fn ascii_value(value: &str) -> Vec<u8> {
                let mut data = value.as_bytes().to_vec();
                data.push(0); // NUL-terminated
                data
            }

            const IFD_HEADER_END: usize = 8 + 2 + 24 + 4; // header + count + 2 entries + next-IFD
            let values: [(u16, Vec<u8>); 2] =
                [(0x010f, ascii_value(make)), (0x0110, ascii_value(model))];

            // Assign out-of-line offsets first (inline values take none).
            let mut offsets = [0u32; 2];
            let mut blob_len = 0usize;
            for (i, (_tag, value)) in values.iter().enumerate() {
                if value.len() > 4 {
                    offsets[i] = (IFD_HEADER_END + blob_len) as u32;
                    blob_len += value.len();
                }
            }

            let mut tiff = Vec::new();
            tiff.extend_from_slice(b"II");
            tiff.extend_from_slice(&42u16.to_le_bytes());
            tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
            tiff.extend_from_slice(&2u16.to_le_bytes()); // entry count
            for (i, (tag, value)) in values.iter().enumerate() {
                tiff.extend_from_slice(&tag.to_le_bytes());
                tiff.extend_from_slice(&2u16.to_le_bytes()); // TIFF ASCII
                tiff.extend_from_slice(&(value.len() as u32).to_le_bytes());
                if value.len() <= 4 {
                    let mut inline = [0u8; 4];
                    inline[..value.len()].copy_from_slice(value);
                    tiff.extend_from_slice(&inline);
                } else {
                    tiff.extend_from_slice(&offsets[i].to_le_bytes());
                }
            }
            tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
            for (_tag, value) in &values {
                if value.len() > 4 {
                    tiff.extend_from_slice(value);
                }
            }

            let mut exif_payload = Vec::new();
            exif_payload.extend_from_slice(b"Exif\0\0");
            exif_payload.extend_from_slice(&tiff);

            let mut segment = Vec::new();
            segment.extend_from_slice(&[0xff, 0xe1]);
            segment.extend_from_slice(&(exif_payload.len() as u16 + 2).to_be_bytes());
            segment.extend_from_slice(&exif_payload);

            let mut out = Vec::with_capacity(jpeg.len() + segment.len());
            out.extend_from_slice(&jpeg[..2]);
            out.extend_from_slice(&segment);
            out.extend_from_slice(&jpeg[2..]);
            out
        }
    }
}
