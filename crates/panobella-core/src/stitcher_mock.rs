use std::path::{Path, PathBuf};

use image::{DynamicImage, GenericImageView, ImageBuffer, Rgba};

use crate::{metrics::StitchMetrics, types::StitchParams};

pub struct StitchOutput {
    pub preview_image: DynamicImage,
    pub metrics: StitchMetrics,
    pub cameras: Vec<crate::types::CameraPose>,
}

fn load_image(path: &Path) -> Result<DynamicImage, crate::Error> {
    crate::input::load_any_image(path, None, None)
}

fn maybe_downscale_for_preview(img: DynamicImage, max_dim: Option<u32>) -> DynamicImage {
    let Some(max_dim) = max_dim else {
        return img;
    };
    let (w, h) = img.dimensions();
    if w <= max_dim && h <= max_dim {
        return img;
    }
    img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
}

pub fn stitch_images(
    inputs: &[PathBuf],
    params: &StitchParams,
) -> Result<StitchOutput, crate::Error> {
    if inputs.len() < 2 {
        return Err(crate::Error::NotEnoughInputs);
    }

    let total_started = std::time::Instant::now();
    let exif_started = std::time::Instant::now();
    let analysis = crate::exif::analyze_inputs(inputs, params.force, params.allow_fisheye)?;
    let exif_ms = exif_started.elapsed().as_millis() as u64;

    let mut warnings = analysis.warnings;
    let exif = analysis.exif;
    let lens = analysis.lens;

    let decode_started = std::time::Instant::now();
    let mut decoded: Vec<DynamicImage> = Vec::with_capacity(inputs.len());
    for (idx, input) in inputs.iter().enumerate() {
        let img = load_image(input.as_path())?;
        let mut img = maybe_downscale_for_preview(img, params.preview_max_dimension);

        if params.allow_fisheye && lens.get(idx).is_some_and(|h| h.likely_fisheye_or_ultrawide) {
            let fov_diag = exif
                .get(idx)
                .and_then(|s| s.as_ref())
                .and_then(|s| s.fov_diag_deg_35mm)
                .unwrap_or(160.0);
            // Use configurable output FOV, defaulting to 90 degrees
            let output_fov = params.fisheye_output_fov_deg.unwrap_or(90.0);
            // Heuristic: convert a fisheye-ish image into a rectilinear view to keep the mock
            // stitcher usable with ultra-wide inputs.
            img = crate::lens::undistort_fisheye_equidistant_to_rectilinear(
                &img,
                crate::lens::FisheyeEquidistantParams {
                    fov_diag_deg: fov_diag,
                },
                crate::lens::RectilinearParams {
                    fov_horiz_deg: output_fov,
                },
                img.width(),
                img.height(),
            )?;
        }

        decoded.push(img);
    }
    let decode_ms = decode_started.elapsed().as_millis() as u64;

    // Deterministic “mock stitch”:
    // - Convert to RGBA8
    // - Place images side-by-side with a small overlap and linear blend in overlap region
    let stitch_started = std::time::Instant::now();
    let overlap_frac = 0.2_f32;
    let rgba: Vec<ImageBuffer<Rgba<u8>, Vec<u8>>> =
        decoded.into_iter().map(|img| img.to_rgba8()).collect();

    let (out, cp_warnings) = if let Some(cps_any) = params.control_points.as_ref() {
        let mut cp_warnings = Vec::new();
        let cps = match cps_any {
            crate::control_points::ControlPoints::V1(v) => Some(v),
            crate::control_points::ControlPoints::V2(_) => {
                cp_warnings.push("control points v2 provided; mock backend translation alignment only supports v1 pairwise control points (use phase-d pipeline for v2)".to_string());
                None
            }
        };

        if let Some(cps) = cps {
            if let Err(e) = cps.validate_basic() {
                cp_warnings.push(format!(
                    "control points invalid; falling back to sequential mock stitch: {e}"
                ));
                (None, cp_warnings)
            } else {
                let translations =
                    crate::control_points::estimate_translations_from_control_points(
                        rgba.len(),
                        &cps.points,
                    )?;

                let mut min_x = 0.0f64;
                let mut min_y = 0.0f64;
                let mut max_x = 0.0f64;
                let mut max_y = 0.0f64;

                for (t, img) in translations.iter().zip(rgba.iter()) {
                    let x0 = t.dx;
                    let y0 = t.dy;
                    let x1 = x0 + img.width() as f64;
                    let y1 = y0 + img.height() as f64;
                    min_x = min_x.min(x0);
                    min_y = min_y.min(y0);
                    max_x = max_x.max(x1);
                    max_y = max_y.max(y1);
                }

                let out_w = ((max_x - min_x).ceil().max(1.0)) as u32;
                let out_h = ((max_y - min_y).ceil().max(1.0)) as u32;

                // Accumulate colors to make overlap blending commutative.
                let mut sum: Vec<[u32; 3]> = vec![[0, 0, 0]; (out_w as usize) * (out_h as usize)];
                let mut count: Vec<u32> = vec![0; (out_w as usize) * (out_h as usize)];

                for (idx, (t, img)) in translations.iter().zip(rgba.iter()).enumerate() {
                    let ox = (t.dx - min_x).round() as i64;
                    let oy = (t.dy - min_y).round() as i64;
                    for y in 0..img.height() as i64 {
                        for x in 0..img.width() as i64 {
                            let tx = ox + x;
                            let ty = oy + y;
                            if tx < 0 || ty < 0 || tx >= out_w as i64 || ty >= out_h as i64 {
                                continue;
                            }
                            let p = img.get_pixel(x as u32, y as u32).0;
                            let i = (ty as usize) * (out_w as usize) + (tx as usize);
                            sum[i][0] += p[0] as u32;
                            sum[i][1] += p[1] as u32;
                            sum[i][2] += p[2] as u32;
                            count[i] += 1;
                        }
                    }
                    if idx == 0 {
                        cp_warnings.push(
                            "manual control points enabled (translation-only mock alignment)"
                                .to_string(),
                        );
                    }
                }

                let mut out = ImageBuffer::from_pixel(out_w, out_h, Rgba([0, 0, 0, 255]));
                for y in 0..out_h as usize {
                    for x in 0..out_w as usize {
                        let i = y * out_w as usize + x;
                        let n = count[i].max(1);
                        out.put_pixel(
                            x as u32,
                            y as u32,
                            Rgba([
                                (sum[i][0] / n) as u8,
                                (sum[i][1] / n) as u8,
                                (sum[i][2] / n) as u8,
                                255,
                            ]),
                        );
                    }
                }
                (Some(out), cp_warnings)
            }
        } else {
            (None, cp_warnings)
        }
    } else {
        (None, Vec::new())
    };

    let out = if let Some(out) = out {
        out
    } else {
        // Default sequential overlap composition used for MVP baselines.
        let out_h = rgba.iter().map(|im| im.height()).max().unwrap_or(1);
        let mut cursor_x: i64 = 0; // end of the composed image so far
        let mut prev_w: i64 = 0;
        let mut segments: Vec<(i64, i64, i64)> = Vec::new(); // (start_x, w, overlap)
        for (idx, img) in rgba.iter().enumerate() {
            let w = img.width() as i64;
            let overlap = if idx == 0 {
                0
            } else {
                ((prev_w.min(w)) as f32 * overlap_frac).round() as i64
            };
            let start_x = cursor_x - overlap;
            segments.push((start_x, w, overlap));
            cursor_x = start_x + w;
            prev_w = w;
        }

        let out_w = cursor_x.max(1) as u32;
        let mut out = ImageBuffer::from_pixel(out_w, out_h, Rgba([0, 0, 0, 255]));

        for ((start_x, w, overlap), img) in segments.into_iter().zip(rgba.iter()) {
            let h = img.height();
            for y in 0..h {
                for x in 0..w {
                    let out_x = start_x + x;
                    let px = img.get_pixel(x as u32, y);

                    if overlap > 0 && x < overlap {
                        let alpha = x as f32 / overlap as f32;
                        let dst = out.get_pixel(out_x as u32, y);
                        let blended = [
                            (dst[0] as f32 * (1.0 - alpha) + px[0] as f32 * alpha) as u8,
                            (dst[1] as f32 * (1.0 - alpha) + px[1] as f32 * alpha) as u8,
                            (dst[2] as f32 * (1.0 - alpha) + px[2] as f32 * alpha) as u8,
                            255,
                        ];
                        out.put_pixel(out_x as u32, y, Rgba(blended));
                    } else {
                        out.put_pixel(out_x as u32, y, *px);
                    }
                }
            }
        }
        out
    };

    let stitch_ms = stitch_started.elapsed().as_millis() as u64;
    let total_ms = total_started.elapsed().as_millis() as u64;

    warnings.extend(cp_warnings);
    let metrics = StitchMetrics {
        backend: "mock".to_string(),
        detector: params.feature_detector.as_str().to_string(),
        projection: params.projection.as_str().to_string(),
        input_images: inputs.len(),
        warnings,
        lens,
        exif,
        reprojection: crate::metrics::ReprojectionStats {
            mean_px: 0.0,
            median_px: 0.0,
            points: 0,
        },
        tracks: None,
        optimizer_report: None,
        timings: crate::metrics::StitchTimings {
            exif_ms,
            decode_ms,
            stitch_ms,
            total_ms,
        },
    };

    Ok(StitchOutput {
        preview_image: DynamicImage::ImageRgba8(out),
        metrics,
        cameras: Vec::new(),
    })
}
