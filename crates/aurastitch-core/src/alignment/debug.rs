//! Debug artifacts for alignment.
//!
//! Provides debug visualizations and data for diagnosing alignment issues.

use image::{DynamicImage, GenericImageView, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Debug artifacts produced during alignment.
#[derive(Debug, Clone, Default)]
pub struct AlignmentDebugArtifacts {
    /// Per-image keypoint density overlays.
    pub keypoint_overlays: Vec<KeypointDensityOverlay>,
    /// Per-pair match visualizations.
    pub match_visualizations: Vec<PairMatchVisualization>,
    /// Match graph visualization.
    pub graph_visualization: Option<GraphVisualization>,
    /// Rejection reasons for failed pairs.
    pub rejection_reasons: BTreeMap<String, String>,
}

/// Keypoint density overlay for a single image.
#[derive(Debug, Clone)]
pub struct KeypointDensityOverlay {
    pub image_idx: u32,
    pub grid_size: u32,
    pub density_grid: Vec<Vec<u32>>,
    pub total_keypoints: u32,
    pub density_image: Option<DynamicImage>,
}

impl KeypointDensityOverlay {
    /// Render a visualization of keypoint density.
    pub fn render(&self) -> DynamicImage {
        let grid_h = self.density_grid.len() as u32;
        let grid_w = if self.density_grid.is_empty() {
            0
        } else {
            self.density_grid[0].len() as u32
        };

        let cell_w = 20u32;
        let cell_h = 20u32;
        let width = grid_w * cell_w;
        let height = grid_h * cell_h;

        let mut img = RgbaImage::new(width, height);

        // Find max density for normalization
        let max_density = self
            .density_grid
            .iter()
            .flat_map(|row| row.iter())
            .copied()
            .max()
            .unwrap_or(1)
            .max(1);

        for (gy, row) in self.density_grid.iter().enumerate() {
            for (gx, &count) in row.iter().enumerate() {
                let intensity = ((count as f32 / max_density as f32) * 255.0) as u8;

                // Heatmap color: black -> blue -> green -> yellow -> red
                let color = if intensity < 64 {
                    Rgba([0, 0, intensity * 4, 255])
                } else if intensity < 128 {
                    Rgba([0, (intensity - 64) * 4, 255, 255])
                } else if intensity < 192 {
                    Rgba([(intensity - 128) * 4, 255, 255 - (intensity - 128) * 4, 255])
                } else {
                    Rgba([255, 255 - (intensity - 192) * 4, 0, 255])
                };

                let x = gx as u32 * cell_w;
                let y = gy as u32 * cell_h;

                for dy in 0..cell_h {
                    for dx in 0..cell_w {
                        img.put_pixel(x + dx, y + dy, color);
                    }
                }
            }
        }

        DynamicImage::ImageRgba8(img)
    }
}

/// Match visualization for a pair.
#[derive(Debug, Clone)]
pub struct PairMatchVisualization {
    pub pair: (u32, u32),
    pub image_i: DynamicImage,
    pub image_j: DynamicImage,
    pub matches_image: Option<DynamicImage>,
    pub inlier_count: u32,
    pub outlier_count: u32,
}

impl PairMatchVisualization {
    /// Render a side-by-side match visualization.
    pub fn render(&self, matches: &[(f32, f32, f32, f32, bool)]) -> DynamicImage {
        let (w1, h1) = self.image_i.dimensions();
        let (w2, h2) = self.image_j.dimensions();

        let output_h = h1.max(h2);
        let output_w = w1 + w2 + 10; // 10px gap

        let mut img = RgbaImage::new(output_w, output_h);

        // Copy images
        for y in 0..h1 {
            for x in 0..w1 {
                let pixel = self.image_i.get_pixel(x, y);
                img.put_pixel(x, y, pixel);
            }
        }

        let offset_x = w1 + 10;
        for y in 0..h2 {
            for x in 0..w2 {
                let pixel = self.image_j.get_pixel(x, y);
                img.put_pixel(offset_x + x, y, pixel);
            }
        }

        // Draw match lines
        for &(x1, y1, x2, y2, is_inlier) in matches {
            let color = if is_inlier {
                Rgba([0, 255, 0, 128]) // Green for inliers
            } else {
                Rgba([255, 0, 0, 64]) // Red for outliers
            };

            // Simple line drawing (Bresenham)
            let x1 = x1 as i32;
            let y1 = y1 as i32;
            let x2 = (x2 as i32) + offset_x as i32;
            let y2 = y2 as i32;

            Self::draw_line(&mut img, x1, y1, x2, y2, color);
        }

        DynamicImage::ImageRgba8(img)
    }

    fn draw_line(img: &mut RgbaImage, mut x0: i32, mut y0: i32, x1: i32, y1: i32, color: Rgba<u8>) {
        let dx = (x1 - x0).abs();
        let dy = (y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx - dy;

        loop {
            if x0 >= 0 && y0 >= 0 && (x0 as u32) < img.width() && (y0 as u32) < img.height() {
                img.put_pixel(x0 as u32, y0 as u32, color);
            }

            if x0 == x1 && y0 == y1 {
                break;
            }

            let e2 = 2 * err;
            if e2 > -dy {
                err -= dy;
                x0 += sx;
            }
            if e2 < dx {
                err += dx;
                y0 += sy;
            }
        }
    }
}

/// Match graph visualization.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphVisualization {
    pub num_images: u32,
    pub num_edges: u32,
    pub is_connected: bool,
    pub node_positions: Vec<(f32, f32)>,
    pub edges: Vec<(u32, u32, f32)>, // (i, j, weight)
}

impl AlignmentDebugArtifacts {
    /// Create a density overlay from detection results.
    pub fn create_density_overlay(
        &mut self,
        image_idx: u32,
        grid_size: u32,
        density_grid: Vec<Vec<u32>>,
        total_keypoints: u32,
    ) {
        let overlay = KeypointDensityOverlay {
            image_idx,
            grid_size,
            density_grid,
            total_keypoints,
            density_image: None,
        };
        self.keypoint_overlays.push(overlay);
    }

    /// Add a rejection reason.
    pub fn add_rejection(&mut self, pair: (u32, u32), reason: String) {
        let key = format!("{}-{}", pair.0.min(pair.1), pair.0.max(pair.1));
        self.rejection_reasons.insert(key, reason);
    }

    /// Get all rendered overlays.
    pub fn render_overlays(&mut self) {
        for overlay in &mut self.keypoint_overlays {
            overlay.density_image = Some(overlay.render());
        }
    }

    /// Save all artifacts to a directory.
    pub fn save_to_dir(&self, dir: &std::path::Path) -> anyhow::Result<()> {
        std::fs::create_dir_all(dir)?;

        // Save density overlays
        for (idx, overlay) in self.keypoint_overlays.iter().enumerate() {
            if let Some(ref img) = overlay.density_image {
                let path = dir.join(format!("keypoints_density_{}.png", idx));
                img.save(&path)?;
            }
        }

        // Save match visualizations
        for viz in self.match_visualizations.iter() {
            if let Some(ref img) = viz.matches_image {
                let path = dir.join(format!("matches_{}-{}.png", viz.pair.0, viz.pair.1));
                img.save(&path)?;
            }
        }

        // Save rejection log
        if !self.rejection_reasons.is_empty() {
            let log_path = dir.join("rejections.json");
            let json = serde_json::to_string_pretty(&self.rejection_reasons)?;
            std::fs::write(&log_path, json)?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_overlay_rendering() {
        let grid = vec![vec![0, 1, 2], vec![3, 4, 5], vec![6, 7, 8]];

        let overlay = KeypointDensityOverlay {
            image_idx: 0,
            grid_size: 10,
            density_grid: grid,
            total_keypoints: 36,
            density_image: None,
        };

        let rendered = overlay.render();
        assert_eq!(rendered.width(), 60); // 3 * 20
        assert_eq!(rendered.height(), 60); // 3 * 20
    }

    #[test]
    fn pair_match_visualization() {
        let img1 = DynamicImage::ImageRgba8(RgbaImage::new(50, 50));
        let img2 = DynamicImage::ImageRgba8(RgbaImage::new(50, 50));

        let viz = PairMatchVisualization {
            pair: (0, 1),
            image_i: img1,
            image_j: img2,
            matches_image: None,
            inlier_count: 10,
            outlier_count: 5,
        };

        let matches = vec![
            (10.0, 10.0, 20.0, 20.0, true),  // Inlier
            (30.0, 30.0, 40.0, 10.0, false), // Outlier
        ];

        let rendered = viz.render(&matches);
        assert_eq!(rendered.width(), 110); // 50 + 50 + 10 gap
        assert_eq!(rendered.height(), 50);
    }

    #[test]
    fn debug_artifacts_save() {
        let mut artifacts = AlignmentDebugArtifacts::default();

        artifacts.create_density_overlay(0, 10, vec![vec![1, 2], vec![3, 4]], 10);
        artifacts.add_rejection((0, 1), "Too few matches".to_string());

        let dir = tempfile::tempdir().unwrap();
        artifacts.render_overlays();

        // Should not panic
        artifacts.save_to_dir(dir.path()).unwrap();

        // Check that files were created
        let files: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(!files.is_empty());
    }
}
