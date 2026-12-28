//! Which photos can be used at a spot of the panorama: the choice the Seams
//! mode offers. Using one is a stroke (`seam_constraint_apply_stroke`).

use std::path::Path;

use panobella_core::panorama::{rotation_matrix_from_yaw_pitch_roll_deg, EditorState};
use panobella_core::render as warp;
use panobella_core::types::CameraPose;

use crate::commands::editor::{editor_get_render_extras_inner, ALIGN_FIRST};
use crate::services::diag::diag_string;
use crate::services::framing::SolvedSet;
use crate::services::preview::{encode_png, encode_preview_frame_bytes, session_project_path};
use crate::AppState;

/// Side of the square crop shown for each photo.
const CROP_PX: u32 = 160;
/// The crop shows a little around the spot.
const CROP_MARGIN: f64 = 1.25;
/// More photos than this at one spot are no longer a choice, and each has to be
/// decoded.
const MAX_CANDIDATES: usize = 8;
/// Photos decoded at the same time.
const DECODERS: usize = 4;

/// A circle on the base canvas.
#[derive(Clone, Copy)]
struct Spot {
    x: f64,
    y: f64,
    radius: f64,
}

/// The base canvas and the way from its pixels to directions.
struct View {
    editor: EditorState,
    rotation: nalgebra::Matrix3<f64>,
    plane_axis: String,
}

impl View {
    fn new(project: &panobella_project::PanobellaProjectV1) -> Self {
        let mut editor = project.editor.clone();
        editor.crop_rect = None;
        let rotation = rotation_matrix_from_yaw_pitch_roll_deg(
            editor.global_yaw_deg,
            editor.global_pitch_deg,
            editor.global_roll_deg,
        )
        .transpose();
        let optimize = project.optimize.as_ref();
        Self {
            editor,
            rotation,
            plane_axis: optimize.map_or("z".into(), |o| o.viewpoint_plane_axis.clone()),
        }
    }

    /// Where a base pixel lies in a photo, if the photo shows it.
    fn source(&self, photo: &Photo, x: f64, y: f64) -> Option<(f64, f64)> {
        if y < -0.5 || y > f64::from(self.editor.output_height) - 0.5 {
            return None;
        }
        let ray =
            warp::world_direction_for_output_with_editor_f64(&self.editor, &self.rotation, x, y);
        let (w, h) = photo.size;
        let rotation = &photo.rotation;
        warp::project_world_dir_to_pixel(rotation, &photo.camera, w, h, ray, &self.plane_axis)
    }
}

struct Photo {
    id: u32,
    camera: CameraPose,
    rotation: nalgebra::Matrix3<f64>,
    size: (u32, u32),
}

/// Photos that show at least half of the spot, best first: the most of it, then
/// the one that has it closest to its middle, where lenses are sharpest.
fn photos_at(view: &View, photos: Vec<Photo>, spot: Spot) -> Vec<Photo> {
    let offsets = (-5..=5).flat_map(|v| (-5..=5).map(move |u| (u, v)));
    let samples: Vec<(f64, f64)> = offsets
        .filter(|(u, v)| u * u + v * v <= 25)
        .map(|(u, v)| {
            let at = |c: f64, o: i32| c + f64::from(o) / 5.0 * spot.radius;
            (at(spot.x, u), at(spot.y, v))
        })
        .collect();
    let mut found: Vec<(usize, f64, Photo)> = photos
        .into_iter()
        .filter_map(|photo| {
            let seen: Vec<_> = samples
                .iter()
                .filter_map(|&(x, y)| view.source(&photo, x, y))
                .collect();
            if seen.len() * 2 < samples.len() {
                return None;
            }
            let (w, h) = (f64::from(photo.size.0), f64::from(photo.size.1));
            let off_centre: f64 = seen
                .iter()
                .map(|(x, y)| (x - w / 2.0).hypot(y - h / 2.0) / w.hypot(h))
                .sum();
            Some((seen.len(), off_centre / seen.len() as f64, photo))
        })
        .collect();
    found.sort_by(|a, b| {
        (b.0.cmp(&a.0))
            .then(a.1.total_cmp(&b.1))
            .then(a.2.id.cmp(&b.2.id))
    });
    found.truncate(MAX_CANDIDATES);
    found.into_iter().map(|(_, _, photo)| photo).collect()
}

/// The spot as `photo` shows it, seen as in the panorama. Transparent where the
/// photo ends.
fn crop_of(view: &View, photo: &Photo, source: &image::RgbaImage, spot: Spot) -> image::RgbaImage {
    let step = 2.0 * CROP_MARGIN * spot.radius / f64::from(CROP_PX);
    // Average the photo's pixels that fall into one of the crop.
    let next = view.source(photo, spot.x + step, spot.y);
    let fine = match (view.source(photo, spot.x, spot.y), next) {
        (Some(a), Some(b)) => ((a.0 - b.0).hypot(a.1 - b.1).ceil() as u32).clamp(1, 8),
        _ => 2,
    };
    image::RgbaImage::from_fn(CROP_PX, CROP_PX, |px, py| {
        let at = |centre: f64, p: u32, sub: u32| {
            let inside = (f64::from(sub) + 0.5) / f64::from(fine);
            centre + (f64::from(p) + inside - f64::from(CROP_PX) / 2.0) * step
        };
        let mut sum = [0.0; 3];
        let mut hits = 0u32;
        for v in 0..fine {
            for u in 0..fine {
                let found = view.source(photo, at(spot.x, px, u), at(spot.y, py, v));
                if let Some((x, y)) = found {
                    let sample = warp::sample_bilinear_rgba8(source, x, y);
                    sum = std::array::from_fn(|c| sum[c] + sample[c]);
                    hits += 1;
                }
            }
        }
        if hits == 0 {
            return image::Rgba([0; 4]);
        }
        let [r, g, b] = sum.map(|c| (c / f64::from(hits)).round().clamp(0.0, 255.0) as u8);
        image::Rgba([r, g, b, (hits * 255 / (fine * fine)) as u8])
    })
}

/// The photo the last solved seams use at the spot; `None` outside the crop.
fn owner_at(
    editor: &EditorState,
    seam: &crate::SeamLabelMapSnapshot,
    (x, y): (f64, f64),
) -> Option<u32> {
    let ((left, top), (w, h)) = (editor.crop_offset(), editor.output_size());
    let cell = |at: f64, from: u32, length: u32, cells: u32| {
        let part = (at + 0.5 - f64::from(from)) / f64::from(length);
        (0.0..1.0)
            .contains(&part)
            .then(|| (part * f64::from(cells)) as usize)
    };
    let column = cell(x, left, w, seam.width)?;
    let row = cell(y, top, h, seam.height)?;
    let label = *seam.labels.get(row * seam.width as usize + column)?;
    (label != u16::MAX).then_some(u32::from(label))
}

/// The photos that show a spot of the base canvas, best first, at most eight:
/// `{current, image_ids}` and one 160 px crop per id. `current` is the photo
/// the seams use there, `null` when no solved seams belong to the project as it
/// is now.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn seam_spot_candidates(
    state: tauri::State<'_, AppState>,
    x: f64,
    y: f64,
    radius: f64,
) -> Result<tauri::ipc::Response, String> {
    let spot = Spot { x, y, radius };
    if ![x, y, radius].iter().all(|v| v.is_finite()) || radius < 0.5 {
        return Err("the spot needs a place and a size".to_string());
    }
    let (project, project_path) = {
        let session = state.session.lock().map_err(|_| "session lock poisoned")?;
        (session.project.clone(), session_project_path(&session))
    };
    let seam = editor_get_render_extras_inner(&state)?.and_then(|extras| extras.seam);
    let frame = tauri::async_runtime::spawn_blocking(move || {
        let dir = project_path.parent().unwrap_or(Path::new("."));
        let current = seam.and_then(|seam| owner_at(&project.editor, &seam, (x, y)));
        let (image_ids, crops) = candidates(&project, dir, spot)?;
        let pngs: Vec<&[u8]> = crops.iter().map(Vec::as_slice).collect();
        let current = current.filter(|&id| project.images.iter().any(|image| image.id == id));
        let meta = serde_json::json!({ "current": current, "image_ids": image_ids });
        encode_preview_frame_bytes(&meta, &pngs)
    })
    .await
    .map_err(|e| format!("spot task failed: {e}"))??;
    Ok(tauri::ipc::Response::new(frame))
}

fn candidates(
    project: &panobella_project::PanobellaProjectV1,
    project_dir: &Path,
    spot: Spot,
) -> Result<(Vec<u32>, Vec<Vec<u8>>), String> {
    let solved = SolvedSet::stored(project, project_dir).ok_or(ALIGN_FIRST)?;
    let included = project.images.iter().filter(|image| image.enabled);
    let photos = included
        .zip(solved.cameras.into_iter().zip(solved.sizes))
        .map(|(image, (camera, size))| Photo {
            id: image.id,
            rotation: warp::camera_rotation_matrix(&camera),
            camera,
            size,
        })
        .collect();
    let view = View::new(project);
    let photos = photos_at(&view, photos, spot);
    let crop = |photo: &Photo| -> Result<Vec<u8>, String> {
        let image = project.images.iter().find(|image| image.id == photo.id);
        let path = project_dir.join(&image.ok_or("photo not found")?.image.path);
        let source = panobella_core::input::load_display_image(&path)
            .map_err(|e| diag_string("seam_spot_candidates", anyhow::Error::new(e)))?
            .to_rgba8();
        encode_png(&image::DynamicImage::ImageRgba8(crop_of(
            &view, photo, &source, spot,
        )))
    };
    let mut crops = Vec::with_capacity(photos.len());
    for group in photos.chunks(DECODERS) {
        let done: Vec<_> = std::thread::scope(|scope| {
            let running: Vec<_> = group
                .iter()
                .map(|photo| scope.spawn(|| crop(photo)))
                .collect();
            running.into_iter().map(|thread| thread.join()).collect()
        });
        for png in done {
            crops.push(png.map_err(|_| "reading a photo failed".to_string())??);
        }
    }
    Ok((photos.iter().map(|photo| photo.id).collect(), crops))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three photos beside each other: ids 0, 2 and 5 at -20, 0 and 20 degrees.
    fn view_and_photos() -> (View, Vec<Photo>) {
        let mut project = crate::services::session::blank_project();
        project.editor.projection = panobella_core::Projection::Spherical;
        project.editor.output_width = 3600;
        project.editor.output_height = 1800;
        let photos = [(0, -20.0), (2, 0.0), (5, 20.0)].map(|(id, yaw)| {
            let camera = CameraPose {
                rotation: panobella_core::euler::rotation_matrix_from_yaw_pitch_roll_deg(
                    yaw, 0.0, 0.0,
                ),
                focal_length_px: 500.0,
                lens: None,
                ca: None,
                translation: None,
            };
            Photo {
                id,
                rotation: warp::camera_rotation_matrix(&camera),
                camera,
                size: (400, 300),
            }
        });
        (View::new(&project), photos.into())
    }

    fn ids(photos: &[Photo]) -> Vec<u32> {
        photos.iter().map(|photo| photo.id).collect()
    }

    #[test]
    fn a_spot_lists_the_photos_that_show_it_best_first() {
        // 10 pixels per degree; the middle photo looks at the canvas centre.
        let spot = |yaw: f64| Spot {
            x: 1800.0 + yaw * 10.0,
            y: 900.0,
            radius: 20.0,
        };
        let at = |yaw| {
            let (view, photos) = view_and_photos();
            ids(&photos_at(&view, photos, spot(yaw)))
        };
        // Each photo sees 21.8 degrees to both sides.
        assert_eq!(at(0.0), [2, 0, 5]);
        assert_eq!(at(12.0), [5, 2]);
        assert_eq!(at(-12.0), [0, 2]);
        assert_eq!(at(30.0), [5]);
        assert!(at(90.0).is_empty());
    }

    #[test]
    fn a_crop_shows_the_spot_upright_and_ends_with_the_photo() {
        let (view, photos) = view_and_photos();
        let source = image::RgbaImage::from_fn(400, 300, |x, y| {
            image::Rgba([(x / 2) as u8, (y / 2) as u8, 0, 255])
        });
        let middle = Spot {
            x: 1799.5,
            y: 899.5,
            radius: 20.0,
        };
        let crop = crop_of(&view, &photos[1], &source, middle);
        let [left, right] = [10, 150].map(|x| crop.get_pixel(x, 80).0);
        let [top, bottom] = [10, 150].map(|y| crop.get_pixel(80, y).0);
        assert!(left[0] < right[0] && top[1] < bottom[1]);
        assert!(crop.get_pixel(80, 80).0[0].abs_diff(100) <= 1);
        assert!(crop.pixels().all(|p| p.0[3] == 255));

        let rim = Spot {
            x: 1800.0 + 218.0,
            ..middle
        };
        let crop = crop_of(&view, &photos[1], &source, rim);
        assert_eq!(crop.get_pixel(10, 80).0[3], 255);
        assert_eq!(crop.get_pixel(150, 80).0[3], 0);
    }

    #[test]
    fn the_owner_is_read_through_the_crop() {
        let editor = EditorState {
            output_width: 100,
            output_height: 100,
            crop_rect: Some(panobella_core::panorama::CropRect {
                x: 20,
                y: 40,
                width: 40,
                height: 20,
            }),
            ..Default::default()
        };
        let seam = crate::SeamLabelMapSnapshot {
            width: 4,
            height: 2,
            labels: vec![0, 0, 3, 3, 0, 0, 3, u16::MAX],
        };
        assert_eq!(owner_at(&editor, &seam, (21.0, 41.0)), Some(0));
        assert_eq!(owner_at(&editor, &seam, (45.0, 41.0)), Some(3));
        assert_eq!(owner_at(&editor, &seam, (59.0, 59.0)), None);
        assert_eq!(owner_at(&editor, &seam, (10.0, 41.0)), None);
    }
}
