//! Special-case imports: dual-fisheye / one-shot 360.
//!
//! Provides import helpers for dual-fisheye images that create two
//! logical sources with appropriate crops, masks, and yaw offsets.

use image::{DynamicImage, GenericImageView};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Dual-fisheye import parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DualFisheyeParams {
    /// Yaw offset for the front lens (degrees).
    pub front_yaw_offset_deg: f32,
    /// Yaw offset for the back lens (degrees).
    pub back_yaw_offset_deg: f32,
    /// Crop region for the front lens (relative coordinates: x, y, w, h).
    pub front_crop: Option<[f32; 4]>,
    /// Crop region for the back lens (relative coordinates: x, y, w, h).
    pub back_crop: Option<[f32; 4]>,
    /// Generate automatic masks for each lens.
    pub auto_mask: bool,
    /// Mask radius as ratio of image height (0.0-0.5).
    pub mask_radius_ratio: f32,
    /// Flip the back lens horizontally.
    pub flip_back_horizontally: bool,
    /// Per-rig quirk workaround: rotate BOTH extracted fisheye eyes by 180
    /// degrees after the split/flip. Set from the quirk table
    /// (`crate::alignment::oneshot_quirks`) for rigs whose vendor metadata
    /// carries a known 180-degree orientation error.
    /// Applied after `flip_back_horizontally`.
    #[serde(default)]
    pub rotate_180: bool,
    /// Output image size.
    pub output_size: Option<(u32, u32)>,
}

impl Default for DualFisheyeParams {
    fn default() -> Self {
        Self {
            front_yaw_offset_deg: 0.0,
            back_yaw_offset_deg: 180.0,
            front_crop: None,
            back_crop: None,
            auto_mask: true,
            mask_radius_ratio: 0.45,
            flip_back_horizontally: true,
            rotate_180: false,
            output_size: None,
        }
    }
}

/// Result of dual-fisheye import.
#[derive(Debug, Clone)]
pub struct DualFisheyeImport {
    /// Path to the original dual-fisheye image.
    pub source_path: PathBuf,
    /// Front lens image (cropped/extracted).
    pub front_image: DynamicImage,
    /// Back lens image (cropped/extracted).
    pub back_image: DynamicImage,
    /// Front lens mask (if generated).
    pub front_mask: Option<image::GrayImage>,
    /// Back lens mask (if generated).
    pub back_mask: Option<image::GrayImage>,
    /// Parameters used for import.
    pub params: DualFisheyeParams,
    /// Metadata about the import.
    pub metadata: DualFisheyeMetadata,
}

/// Metadata about dual-fisheye import.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DualFisheyeMetadata {
    pub original_width: u32,
    pub original_height: u32,
    pub front_crop_applied: bool,
    pub back_crop_applied: bool,
    pub front_yaw_applied: f32,
    pub back_yaw_applied: f32,
    pub expected_overlap_degrees: f32,
}

/// Dual-fisheye processor.
pub struct DualFisheyeProcessor;

/// Open an image with content-based format detection.
///
/// `image::open` sniffs the format from the file EXTENSION and rejects
/// vendor extensions like `.insp` (Insta360 360-photo, a JPEG container);
/// one-shot 360 sources must be accepted by content.
/// Unlike the extension path this never applies EXIF orientation, matching
/// the historical `image::open` behavior for existing formats.
fn open_content_sniffed(path: &Path) -> crate::alignment::Result<DynamicImage> {
    let file = crate::input_guard::open_regular_file(path).map_err(|e| {
        crate::alignment::AlignmentError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            e.to_string(),
        ))
    })?;
    let mut reader = image::ImageReader::new(std::io::BufReader::new(file));
    reader = reader
        .with_guessed_format()
        .map_err(|e| io_error_other(e.to_string()))?;
    reader.decode().map_err(|e| io_error_other(e.to_string()))
}

fn io_error_other(message: String) -> crate::alignment::AlignmentError {
    crate::alignment::AlignmentError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        message,
    ))
}

impl DualFisheyeProcessor {
    /// Process a dual-fisheye image into two separate images.
    pub fn process(
        image_path: &Path,
        params: &DualFisheyeParams,
    ) -> crate::alignment::Result<DualFisheyeImport> {
        // Load the image
        let image = open_content_sniffed(image_path)?;

        let (orig_w, orig_h) = image.dimensions();

        // Determine crop regions
        let front_crop = params.front_crop.unwrap_or({
            // Default: left half
            [0.0, 0.0, 0.5, 1.0]
        });

        let back_crop = params.back_crop.unwrap_or({
            // Default: right half
            [0.5, 0.0, 0.5, 1.0]
        });

        // Extract front lens (clone for second extraction)
        let front_image = Self::extract_region(image.clone(), front_crop, params.output_size)?;

        // Extract back lens
        let back_image = Self::extract_region(image, back_crop, params.output_size)?;

        // Generate masks if requested
        let (front_mask, back_mask) = if params.auto_mask {
            let front_mask = Self::generate_circular_mask(
                front_image.width(),
                front_image.height(),
                params.mask_radius_ratio,
            );
            let back_mask = Self::generate_circular_mask(
                back_image.width(),
                back_image.height(),
                params.mask_radius_ratio,
            );
            (Some(front_mask), Some(back_mask))
        } else {
            (None, None)
        };

        // Apply horizontal flip to back if requested
        let back_image = if params.flip_back_horizontally {
            image::DynamicImage::ImageRgba8(image::imageops::flip_horizontal(
                &back_image.to_rgba8(),
            ))
        } else {
            back_image
        };

        // Per-rig quirk workaround: rotate both eyes 180 degrees (see
        // `DualFisheyeParams::rotate_180`). Deterministic: imageops::rotate180
        // is an exact pixel remap.
        let (front_image, back_image) = if params.rotate_180 {
            let front = front_image.to_rgba8();
            let back = back_image.to_rgba8();
            (
                image::DynamicImage::ImageRgba8(image::imageops::rotate180(&front)),
                image::DynamicImage::ImageRgba8(image::imageops::rotate180(&back)),
            )
        } else {
            (front_image, back_image)
        };

        // Calculate expected overlap (dual-fisheye typically has narrow overlap ring)
        let expected_overlap =
            Self::calculate_expected_overlap(&front_crop, &back_crop, params.mask_radius_ratio);

        let metadata = DualFisheyeMetadata {
            original_width: orig_w,
            original_height: orig_h,
            front_crop_applied: front_crop != [0.0, 0.0, 1.0, 1.0],
            back_crop_applied: back_crop != [0.0, 0.0, 1.0, 1.0],
            front_yaw_applied: params.front_yaw_offset_deg,
            back_yaw_applied: params.back_yaw_offset_deg,
            expected_overlap_degrees: expected_overlap,
        };

        Ok(DualFisheyeImport {
            source_path: image_path.to_path_buf(),
            front_image,
            back_image,
            front_mask,
            back_mask,
            params: params.clone(),
            metadata,
        })
    }

    /// Process multiple dual-fisheye images.
    pub fn process_batch(
        image_paths: &[PathBuf],
        params: &DualFisheyeParams,
    ) -> crate::alignment::Result<Vec<DualFisheyeImport>> {
        let mut results = Vec::new();
        for path in image_paths {
            results.push(Self::process(path, params)?);
        }
        Ok(results)
    }

    /// Extract a region from an image.
    fn extract_region(
        mut image: DynamicImage,
        crop: [f32; 4],
        output_size: Option<(u32, u32)>,
    ) -> crate::alignment::Result<DynamicImage> {
        let (w, h) = image.dimensions();

        let x = (crop[0] * w as f32) as u32;
        let y = (crop[1] * h as f32) as u32;
        let width = (crop[2] * w as f32) as u32;
        let height = (crop[3] * h as f32) as u32;

        // Ensure valid dimensions
        let x = x.min(w - 1);
        let y = y.min(h - 1);
        let width = width.min(w - x);
        let height = height.min(h - y);

        let cropped = image.crop(x, y, width, height);

        // Resize if output size specified
        if let Some((out_w, out_h)) = output_size {
            Ok(cropped.resize(out_w, out_h, image::imageops::Lanczos3))
        } else {
            Ok(cropped)
        }
    }

    /// Generate a circular exclusion mask for a fisheye lens.
    ///
    /// semantics (the render/blend mask convention in this repo,
    /// see `render::MaskImage::sample_nearest`): the stored value is the
    /// EXCLUDE weight, so 0 = fully included and 255 = fully excluded. A
    /// grayscale mask survives the PNG round-trip into the RGB loader with
    /// the same value in every channel, so the red channel here is the
    /// exclude weight the blend actually consumes. (The historical polarity
    /// was inverted — center 255 — which excluded the entire lens center at
    /// render time and blacked out the panorama.)
    ///
    /// The circle is centered on the lens-model principal point
    /// (`((w-1)/2, (h-1)/2)`, matching `LensParams::from_fisheye_circle` —
    /// NOT the `w/2` pixel-grid center) so mask-included pixels always lie
    /// inside the image circle and keep a valid lens bearing.
    fn generate_circular_mask(width: u32, height: u32, radius_ratio: f32) -> image::GrayImage {
        let mut mask = image::GrayImage::new(width, height);

        let cx = (width.max(1) as f32 - 1.0) * 0.5;
        let cy = (height.max(1) as f32 - 1.0) * 0.5;
        let radius = (height.max(1) as f32 * radius_ratio).min(cx).min(cy);

        // Resolution-independent soft edge: the ramp width scales with the
        // circle, not with a constant pixel count. A fixed 5px ramp spans the
        // whole shaved annulus (radius → image rim) only by accident at small
        // eye sizes: on a 256px eye it covers 86.4°..90.0° of fisheye angle,
        // but on a 2048px rig eye the same 5px ends at 86.84°, and every
        // bearing beyond it hits exclude weight 255 — which the renderer's
        // `mask_adjusted_weight` (`keep = 1 − exclude`) multiplies to exactly
        // zero, hard-dropping VALID rim content. On the one-shot 360 path that
        // deleted ~12% of the equirect canvas in bands around the seam
        // meridians and the poles (dual-fisheye-oneshot: 98.45% gate-path
        // coverage vs 88.1% through the pipeline-scale render). 15% of the
        // radius keeps the ramp end past the image rim for every shipped
        // preset (radius·1.15 ≥ rim ⟺ ratio ≥ 0.435; presets run 0.45..0.48)
        // so rim content keeps a partial blend weight at any eye resolution,
        // while corners outside the image circle still saturate at 255.
        let feather = (radius * 0.15).max(5.0);

        for y in 0..height {
            for x in 0..width {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let dist = (dx * dx + dy * dy).sqrt();

                let value = if dist <= radius {
                    0 // Inside circle: fully included (exclude weight 0)
                } else if dist <= radius + feather {
                    // Feather edge
                    let t = (dist - radius) / feather;
                    (t * 255.0) as u8
                } else {
                    255 // Outside: excluded
                };

                mask.put_pixel(x, y, image::Luma([value]));
            }
        }

        mask
    }

    /// Calculate expected overlap between two fisheye lenses.
    fn calculate_expected_overlap(
        front_crop: &[f32; 4],
        back_crop: &[f32; 4],
        mask_radius_ratio: f32,
    ) -> f32 {
        // For side-by-side dual-fisheye:
        // Front covers 180deg, back covers 180deg
        // Each extends to ~90deg from center
        // Overlap is typically the outer ring of each fisheye

        let front_right_edge = front_crop[0] + front_crop[2];
        let back_left_edge = back_crop[0];

        // If crops overlap or are adjacent
        if front_right_edge > back_left_edge {
            // Estimate overlap based on crop overlap
            let overlap_ratio = (front_right_edge - back_left_edge) / front_crop[2];
            overlap_ratio * 30.0 // Roughly 30 degrees max overlap
        } else {
            // Use mask radius to estimate
            (1.0 - mask_radius_ratio) * 45.0
        }
    }

    /// Detect if an image might be dual-fisheye based on aspect ratio.
    pub fn detect_dual_fisheye(image_path: &Path) -> crate::alignment::Result<bool> {
        let image = open_content_sniffed(image_path)?;

        let (w, h) = image.dimensions();
        let aspect_ratio = w as f32 / h as f32;

        // Dual-fisheye typically has aspect ratio around 2:1 or wider
        Ok(aspect_ratio > 1.8)
    }

    /// Create alignment-ready source images from dual-fisheye import.
    ///
    /// Returns a list of (image, yaw_offset, mask) tuples ready for alignment.
    pub fn to_alignment_sources(
        &self,
        import: &DualFisheyeImport,
    ) -> Vec<(DynamicImage, f32, Option<image::GrayImage>)> {
        vec![
            (
                import.front_image.clone(),
                import.params.front_yaw_offset_deg,
                import.front_mask.clone(),
            ),
            (
                import.back_image.clone(),
                import.params.back_yaw_offset_deg,
                import.back_mask.clone(),
            ),
        ]
    }
}

/// Configuration for one-shot 360 cameras.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Oneshot360Config {
    /// Camera model/type.
    pub camera_model: String,
    /// Use dual-fisheye processing.
    pub use_dual_fisheye: bool,
    /// Specific parameters for this camera.
    pub params: DualFisheyeParams,
}

impl Oneshot360Config {
    /// Preset for Ricoh Theta cameras.
    pub fn ricoh_theta() -> Self {
        Self {
            camera_model: "Ricoh Theta".to_string(),
            use_dual_fisheye: true,
            params: DualFisheyeParams {
                front_yaw_offset_deg: 0.0,
                back_yaw_offset_deg: 180.0,
                front_crop: Some([0.0, 0.0, 0.5, 1.0]),
                back_crop: Some([0.5, 0.0, 0.5, 1.0]),
                auto_mask: true,
                mask_radius_ratio: 0.48,
                flip_back_horizontally: true,
                rotate_180: false,
                output_size: Some((2048, 2048)),
            },
        }
    }

    /// Preset for Insta360 cameras.
    pub fn insta360() -> Self {
        Self {
            camera_model: "Insta360".to_string(),
            use_dual_fisheye: true,
            params: DualFisheyeParams {
                front_yaw_offset_deg: 0.0,
                back_yaw_offset_deg: 180.0,
                front_crop: Some([0.0, 0.0, 0.5, 1.0]),
                back_crop: Some([0.5, 0.0, 0.5, 1.0]),
                auto_mask: true,
                mask_radius_ratio: 0.47,
                flip_back_horizontally: true,
                rotate_180: false,
                output_size: Some((2560, 2560)),
            },
        }
    }

    /// Preset for GoPro MAX.
    pub fn gopro_max() -> Self {
        Self {
            camera_model: "GoPro MAX".to_string(),
            use_dual_fisheye: true,
            params: DualFisheyeParams {
                front_yaw_offset_deg: 0.0,
                back_yaw_offset_deg: 180.0,
                front_crop: Some([0.0, 0.0, 0.5, 1.0]),
                back_crop: Some([0.5, 0.0, 0.5, 1.0]),
                auto_mask: true,
                mask_radius_ratio: 0.46,
                flip_back_horizontally: true,
                rotate_180: false,
                output_size: Some((1920, 1920)),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_fisheye_params_default() {
        let params = DualFisheyeParams::default();
        assert_eq!(params.front_yaw_offset_deg, 0.0);
        assert_eq!(params.back_yaw_offset_deg, 180.0);
        assert!(params.auto_mask);
        assert!(!params.rotate_180);
    }

    /// The quirk-driven `rotate_180` field must be optional in serialized
    /// params: older JSON without the field deserializes with `false` and
    /// keeps the historical split behavior byte-identical.
    #[test]
    fn dual_fisheye_params_serde_legacy_json_compat() {
        let legacy: DualFisheyeParams =
            serde_json::from_str(r#"{"front_yaw_offset_deg":0.0,"back_yaw_offset_deg":180.0,"auto_mask":true,"mask_radius_ratio":0.45,"flip_back_horizontally":true}"#)
                .unwrap();
        assert!(!legacy.rotate_180);
        let round: DualFisheyeParams =
            serde_json::from_value(serde_json::to_value(&legacy).unwrap()).unwrap();
        assert_eq!(round, legacy);
    }

    /// The quirk workaround rotates both extracted eyes by exactly 180
    /// degrees (a point remap, not a resize).
    #[test]
    fn rotate_180_quirk_rotates_both_eyes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rig.png");
        // 8x4 image with a distinct pixel in the top-left of the front half.
        let mut img = image::RgbaImage::new(8, 4);
        img.put_pixel(0, 0, image::Rgba([1, 2, 3, 255]));
        img.put_pixel(7, 3, image::Rgba([200, 201, 202, 255]));
        image::DynamicImage::ImageRgba8(img).save(&path).unwrap();

        let base = DualFisheyeParams {
            auto_mask: false,
            flip_back_horizontally: false,
            rotate_180: true,
            ..DualFisheyeParams::default()
        };
        let import = DualFisheyeProcessor::process(&path, &base).unwrap();
        // Front half is columns 0..4: the (0,0) marker rotates to (3,3) of
        // the 4x4 front crop.
        let front = import.front_image.to_rgba8();
        assert_eq!(front.dimensions(), (4, 4));
        assert_eq!(front.get_pixel(3, 3).0, [1, 2, 3, 255]);
        // The (7,3) marker lives in the back half and rotates to (0,0) of the
        // 4x4 back crop.
        let back = import.back_image.to_rgba8();
        assert_eq!(back.get_pixel(0, 0).0, [200, 201, 202, 255]);

        // Without the quirk the pixels stay put.
        let plain = DualFisheyeParams {
            auto_mask: false,
            flip_back_horizontally: false,
            ..DualFisheyeParams::default()
        };
        let import = DualFisheyeProcessor::process(&path, &plain).unwrap();
        let front = import.front_image.to_rgba8();
        assert_eq!(front.get_pixel(0, 0).0, [1, 2, 3, 255]);
    }

    #[test]
    fn oneshot_configs() {
        let ricoh = Oneshot360Config::ricoh_theta();
        assert_eq!(ricoh.camera_model, "Ricoh Theta");
        assert!(ricoh.use_dual_fisheye);

        let insta = Oneshot360Config::insta360();
        assert_eq!(insta.camera_model, "Insta360");

        let gopro = Oneshot360Config::gopro_max();
        assert_eq!(gopro.camera_model, "GoPro MAX");
    }

    #[test]
    fn circular_mask_generation() {
        // exclusion polarity: the value IS the exclude weight,
        // so the included center is 0 and the excluded corner is 255 (see
        // `render::MaskImage::sample_nearest`, red = exclude).
        let mask = DualFisheyeProcessor::generate_circular_mask(100, 100, 0.4);

        assert_eq!(mask.width(), 100);
        assert_eq!(mask.height(), 100);

        // Center should be fully included (exclude weight 0)
        let center = mask.get_pixel(50, 50).0[0];
        assert_eq!(center, 0);

        // Corner should be excluded (exclude weight 255)
        let corner = mask.get_pixel(0, 0).0[0];
        assert_eq!(corner, 255);
    }

    #[test]
    fn circular_mask_soft_edge_is_resolution_independent() {
        // The exclude ramp must span the shaved annulus (mask circle → image
        // rim) at EVERY eye resolution: a ramp that ends before the rim
        // saturates at 255 and the renderer's `keep = 1 − exclude` weight
        // hard-drops valid rim content (the pipeline-scale coverage loss on
        // the one-shot 360 path). At 2048px with the 0.48 default ratio the
        // rim (r = 1023.5px) must still carry a partial exclude weight, and
        // no pixel inside the rim may be fully excluded.
        let mask = DualFisheyeProcessor::generate_circular_mask(2048, 2048, 0.48);
        let (w, h) = (mask.width(), mask.height());
        let cx = (w as f32 - 1.0) * 0.5;
        let cy = (h as f32 - 1.0) * 0.5;
        let rim = cx; // inscribed-circle rim for the square eye
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist <= rim {
                    assert_ne!(
                        mask.get_pixel(x, y).0[0],
                        255,
                        "fully-excluded pixel inside the image rim at ({x},{y})"
                    );
                }
            }
        }
        // ... while the corners stay fully excluded.
        assert_eq!(mask.get_pixel(0, 0).0[0], 255);

        // The ramp must also survive the SHIPPED PRESET range: the smallest
        // ratio (0.45, `DualFisheyeParams::default`) must still keep a
        // partial exclude weight at the image rim at rig resolution.
        let mask = DualFisheyeProcessor::generate_circular_mask(2048, 2048, 0.45);
        let cx = 1023.5f32;
        let rim_px = cx as i64;
        let rim_value = mask.get_pixel(rim_px as u32, 1024).0[0];
        assert!(
            rim_value < 255,
            "image rim fully excluded at ratio 0.45 (value {rim_value})"
        );
        assert_eq!(mask.get_pixel(0, 0).0[0], 255);

        // And at fixture scale the shape contract is unchanged: included
        // center, excluded corner.
        let small = DualFisheyeProcessor::generate_circular_mask(256, 256, 0.48);
        assert_eq!(small.get_pixel(128, 128).0[0], 0);
        assert_eq!(small.get_pixel(0, 0).0[0], 255);
    }

    #[test]
    fn expected_overlap_calculation() {
        let front = [0.0, 0.0, 0.5, 1.0];
        let back = [0.5, 0.0, 0.5, 1.0];

        let overlap = DualFisheyeProcessor::calculate_expected_overlap(&front, &back, 0.45);
        assert!(overlap > 0.0 && overlap < 45.0);
    }

    #[test]
    fn dual_fisheye_detection_aspect_ratio() {
        // Create temp test images
        let dir = tempfile::tempdir().unwrap();

        // Wide image (likely dual-fisheye)
        let wide_path = dir.path().join("wide.png");
        let wide_img = image::DynamicImage::ImageRgba8(image::RgbaImage::new(2000, 1000));
        wide_img.save(&wide_path).unwrap();

        assert!(DualFisheyeProcessor::detect_dual_fisheye(&wide_path).unwrap());

        // Square image (unlikely dual-fisheye)
        let square_path = dir.path().join("square.png");
        let square_img = image::DynamicImage::ImageRgba8(image::RgbaImage::new(1000, 1000));
        square_img.save(&square_path).unwrap();

        assert!(!DualFisheyeProcessor::detect_dual_fisheye(&square_path).unwrap());
    }
}
