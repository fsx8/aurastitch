use crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg;
use crate::render::{bearing_from_pixel_for_projection, world_direction_for_output};
use crate::types::Projection;
use image::{DynamicImage, RgbaImage};

/// Representation of a cube face in a cubemap.
///
/// Orientations follow AuraStitch's world coordinate system:
/// +Z forward, +X right, +Y up.
///
/// Facing directions:
/// - Front: +Z (yaw 0)
/// - Back: -Z (yaw 180)
/// - Left: -X (yaw -90)
/// - Right: +X (yaw 90)
/// - Up: +Y (pitch -90)
/// - Down: -Y (pitch 90)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CubeFace {
    Front,
    Back,
    Left,
    Right,
    Up,
    Down,
}

impl CubeFace {
    pub fn all() -> [Self; 6] {
        [
            Self::Front,
            Self::Back,
            Self::Left,
            Self::Right,
            Self::Up,
            Self::Down,
        ]
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Front => "front",
            Self::Back => "back",
            Self::Left => "left",
            Self::Right => "right",
            Self::Up => "up",
            Self::Down => "down",
        }
    }

    pub fn rotation_matrix(&self) -> nalgebra::Matrix3<f64> {
        match self {
            Self::Front => rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 0.0),
            Self::Back => rotation_matrix_from_yaw_pitch_roll_deg(180.0, 0.0, 0.0),
            Self::Left => rotation_matrix_from_yaw_pitch_roll_deg(-90.0, 0.0, 0.0),
            Self::Right => rotation_matrix_from_yaw_pitch_roll_deg(90.0, 0.0, 0.0),
            Self::Up => rotation_matrix_from_yaw_pitch_roll_deg(0.0, -90.0, 0.0),
            Self::Down => rotation_matrix_from_yaw_pitch_roll_deg(0.0, 90.0, 0.0),
        }
    }
}

pub fn equirect_to_cube_faces(
    equirect: &DynamicImage,
    face_size: u32,
) -> Vec<(CubeFace, RgbaImage)> {
    let equirect_rgba = equirect.to_rgba8();
    let (eq_w, eq_h) = equirect_rgba.dimensions();

    CubeFace::all()
        .iter()
        .map(|&face| {
            let mut face_img = RgbaImage::new(face_size, face_size);
            let rot = face.rotation_matrix();
            // We want to map face pixels to world directions.
            // A rectilinear projection with 90 deg HFOV on a square face (aspect 1.0)
            // will have 90 deg VFOV too.
            for y in 0..face_size {
                for x in 0..face_size {
                    // world_direction_for_output uses 90.0 HFOV by default for Rectilinear.
                    let wdir_local = world_direction_for_output(
                        Projection::Rectilinear,
                        face_size,
                        face_size,
                        x,
                        y,
                    );
                    // Rotate local direction to world direction.
                    let wdir_world = rot * wdir_local;

                    // Map world direction back to equirectangular (Spherical) coordinates.
                    if let Some((eq_x, eq_y)) = bearing_from_pixel_for_projection(
                        Projection::Spherical,
                        eq_w,
                        eq_h,
                        wdir_world,
                        90.0, // not used for spherical
                    ) {
                        // Bilinear sample with horizontal wrap for equirectangular
                        let sample = sample_bilinear_rgba8_wrapped_h(&equirect_rgba, eq_x, eq_y);
                        face_img.put_pixel(x, y, image::Rgba(sample));
                    }
                }
            }
            (face, face_img)
        })
        .collect()
}

pub fn cube_faces_to_equirect(
    faces: &[(CubeFace, RgbaImage)],
    out_w: u32,
    out_h: u32,
) -> RgbaImage {
    let mut equirect = RgbaImage::new(out_w, out_h);
    let face_map: std::collections::HashMap<_, _> = faces.iter().map(|(f, img)| (f, img)).collect();

    for y in 0..out_h {
        for x in 0..out_w {
            let wdir_world = world_direction_for_output(Projection::Spherical, out_w, out_h, x, y);

            // For this world direction, find which cube face it hits.
            // The face is determined by the dominant axis.
            let (face, wdir_local) = world_to_cube_face_wdir(wdir_world);

            if let Some(face_img) = face_map.get(&face) {
                let (f_w, f_h) = face_img.dimensions();
                // Map local wdir to face pixels using Rectilinear projection with 90 deg HFOV.
                if let Some((fx, fy)) = bearing_from_pixel_for_projection(
                    Projection::Rectilinear,
                    f_w,
                    f_h,
                    wdir_local,
                    90.0,
                ) {
                    let sample = sample_bilinear_rgba8_clamped(face_img, fx, fy);
                    equirect.put_pixel(x, y, image::Rgba(sample));
                }
            }
        }
    }
    equirect
}

fn world_to_cube_face_wdir(wdir: nalgebra::Vector3<f64>) -> (CubeFace, nalgebra::Vector3<f64>) {
    let abs_x = wdir.x.abs();
    let abs_y = wdir.y.abs();
    let abs_z = wdir.z.abs();

    if abs_x >= abs_y && abs_x >= abs_z {
        if wdir.x > 0.0 {
            // Right: rot = yaw 90. inv_rot = yaw -90.
            (
                CubeFace::Right,
                CubeFace::Right.rotation_matrix().transpose() * wdir,
            )
        } else {
            // Left: rot = yaw -90. inv_rot = yaw 90.
            (
                CubeFace::Left,
                CubeFace::Left.rotation_matrix().transpose() * wdir,
            )
        }
    } else if abs_y >= abs_x && abs_y >= abs_z {
        if wdir.y > 0.0 {
            // Up: rot = pitch -90. inv_rot = pitch 90.
            (
                CubeFace::Up,
                CubeFace::Up.rotation_matrix().transpose() * wdir,
            )
        } else {
            // Down: rot = pitch 90. inv_rot = pitch -90.
            (
                CubeFace::Down,
                CubeFace::Down.rotation_matrix().transpose() * wdir,
            )
        }
    } else {
        if wdir.z > 0.0 {
            // Front: rot = identity.
            (
                CubeFace::Front,
                CubeFace::Front.rotation_matrix().transpose() * wdir,
            )
        } else {
            // Back: rot = yaw 180.
            (
                CubeFace::Back,
                CubeFace::Back.rotation_matrix().transpose() * wdir,
            )
        }
    }
}

fn sample_bilinear_rgba8_clamped(img: &RgbaImage, x: f64, y: f64) -> [u8; 4] {
    if img.width() == 0 || img.height() == 0 {
        return [0, 0, 0, 0];
    }
    let w = img.width() as f64;
    let h = img.height() as f64;
    let x = x.clamp(0.0, w - 1.0);
    let y = y.clamp(0.0, h - 1.0);

    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(img.width() - 1);
    let y1 = (y0 + 1).min(img.height() - 1);

    let tx = x - x.floor();
    let ty = y - y.floor();

    let p00 = img.get_pixel(x0, y0).0;
    let p10 = img.get_pixel(x1, y0).0;
    let p01 = img.get_pixel(x0, y1).0;
    let p11 = img.get_pixel(x1, y1).0;

    let lerp = |a: f64, b: f64, t: f64| a * (1.0 - t) + b * t;
    let mut out = [0u8; 4];
    for c in 0..4 {
        let a0 = lerp(p00[c] as f64, p10[c] as f64, tx);
        let a1 = lerp(p01[c] as f64, p11[c] as f64, tx);
        out[c] = lerp(a0, a1, ty).round() as u8;
    }
    out
}

fn sample_bilinear_rgba8_wrapped_h(img: &RgbaImage, x: f64, y: f64) -> [u8; 4] {
    if img.width() == 0 || img.height() == 0 {
        return [0, 0, 0, 0];
    }
    let w = img.width() as f64;
    let h = img.height() as f64;

    // Horizontal wrap
    let x = x.rem_euclid(w);
    // Vertical clamp
    let y = y.clamp(0.0, h - 1.0);

    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1) % img.width();
    let y1 = (y0 + 1).min(img.height() - 1);

    let tx = x - x.floor();
    let ty = y - y.floor();

    let p00 = img.get_pixel(x0, y0).0;
    let p10 = img.get_pixel(x1, y0).0;
    let p01 = img.get_pixel(x0, y1).0;
    let p11 = img.get_pixel(x1, y1).0;

    let lerp = |a: f64, b: f64, t: f64| a * (1.0 - t) + b * t;
    let mut out = [0u8; 4];
    for c in 0..4 {
        let a0 = lerp(p00[c] as f64, p10[c] as f64, tx);
        let a1 = lerp(p01[c] as f64, p11[c] as f64, tx);
        out[c] = lerp(a0, a1, ty).round() as u8;
    }
    out
}

/// Detect cube faces from a list of file paths based on naming convention.
pub fn detect_cube_faces(paths: &[std::path::PathBuf]) -> Vec<(CubeFace, std::path::PathBuf)> {
    let mut detected = Vec::new();
    for path in paths {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();

        // Tokenize into alphanumeric words to avoid substring false-positives
        // (e.g. "background" should not match "back").
        let mut words = Vec::new();
        let mut cur = String::new();
        for ch in stem.chars() {
            if ch.is_ascii_alphanumeric() {
                cur.push(ch);
            } else if !cur.is_empty() {
                words.push(cur);
                cur = String::new();
            }
        }
        if !cur.is_empty() {
            words.push(cur);
        }

        let has = |w: &str| words.iter().any(|s| s == w);
        let has_pair = |a: &str, b: &str| has(a) && has(b);

        let face = if has("px") || has("posx") || has_pair("pos", "x") || has_pair("positive", "x")
        {
            Some(CubeFace::Right)
        } else if has("nx") || has("negx") || has_pair("neg", "x") || has_pair("negative", "x") {
            Some(CubeFace::Left)
        } else if has("py") || has("posy") || has_pair("pos", "y") || has_pair("positive", "y") {
            Some(CubeFace::Up)
        } else if has("ny") || has("negy") || has_pair("neg", "y") || has_pair("negative", "y") {
            Some(CubeFace::Down)
        } else if has("pz") || has("posz") || has_pair("pos", "z") || has_pair("positive", "z") {
            Some(CubeFace::Front)
        } else if has("nz") || has("negz") || has_pair("neg", "z") || has_pair("negative", "z") {
            Some(CubeFace::Back)
        } else if has("front") {
            Some(CubeFace::Front)
        } else if has("back") {
            Some(CubeFace::Back)
        } else if has("left") {
            Some(CubeFace::Left)
        } else if has("right") {
            Some(CubeFace::Right)
        } else if has("up") {
            Some(CubeFace::Up)
        } else if has("down") {
            Some(CubeFace::Down)
        } else {
            None
        };

        if let Some(face) = face {
            detected.push((face, path.clone()));
        }
    }
    detected
}

/// Extract a single cube face from an equirectangular image.
pub fn extract_cube_face(equirect: &DynamicImage, face: CubeFace, face_size: u32) -> RgbaImage {
    let equirect_rgba = equirect.to_rgba8();
    let (eq_w, eq_h) = equirect_rgba.dimensions();
    let mut face_img = RgbaImage::new(face_size, face_size);
    if eq_w == 0 || eq_h == 0 || face_size == 0 {
        return face_img;
    }
    let rot = face.rotation_matrix();

    for y in 0..face_size {
        for x in 0..face_size {
            let wdir_local =
                world_direction_for_output(Projection::Rectilinear, face_size, face_size, x, y);
            let wdir_world = rot * wdir_local;

            if let Some((eq_x, eq_y)) = bearing_from_pixel_for_projection(
                Projection::Spherical,
                eq_w,
                eq_h,
                wdir_world,
                90.0,
            ) {
                let sample = sample_bilinear_rgba8_wrapped_h(&equirect_rgba, eq_x, eq_y);
                face_img.put_pixel(x, y, image::Rgba(sample));
            }
        }
    }
    face_img
}

/// Create a nadir patch configuration (centered at bottom).
pub fn create_nadir_patch(project_w: u32, project_h: u32, patch_size: u32) -> crate::patch::Patch {
    let w = patch_size.min(project_w).max(1);
    let h = patch_size.min(project_h).max(1);
    let x = (project_w / 2).saturating_sub(w / 2);
    let y = project_h.saturating_sub(h);

    crate::patch::Patch {
        id: "nadir_patch".to_string(),
        name: "Nadir Patch".to_string(),
        enabled: true,
        region: crate::panorama::CropRect {
            x,
            y,
            width: w,
            height: h,
        },
        mask: None,
        source: crate::patch::PatchSource::Clone {
            source_yaw_deg: 0.0,
            source_pitch_deg: 90.0,
            clone_image_id: None,
        },
        opacity: 1.0,
        feather: 20.0,
        priority: 100,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pole-row coverage pin: the exact-pole equirect rows (lat = +/-90) are
    /// the Up/Down face centers in world space, so `cube_faces_to_equirect`
    /// resolves them through the ordinary face path (face-local z = +1 at the
    /// face center, never culled) and every pole-row pixel must be written.
    /// Each face carries a distinct solid color, so the pole rows must equal
    /// the pole faces' colors exactly and stay fully opaque.
    #[test]
    fn cube_to_equirect_pole_rows_are_opaque_pole_face_colors() {
        let face_size = 8;
        let cases = [
            (CubeFace::Front, [10, 20, 30, 255]),
            (CubeFace::Back, [40, 50, 60, 255]),
            (CubeFace::Left, [70, 80, 90, 255]),
            (CubeFace::Right, [100, 110, 120, 255]),
            (CubeFace::Up, [130, 140, 150, 255]),
            (CubeFace::Down, [160, 170, 180, 255]),
        ];
        let faces: Vec<(CubeFace, RgbaImage)> = cases
            .iter()
            .map(|(face, color)| {
                (
                    *face,
                    RgbaImage::from_pixel(face_size, face_size, image::Rgba(*color)),
                )
            })
            .collect();

        // Both even and odd output sizes (the exact-pole rows are rows 0 and
        // h-1 for every height).
        for (out_w, out_h) in [(16u32, 8u32), (15u32, 7u32)] {
            let eq = cube_faces_to_equirect(&faces, out_w, out_h);
            let up_color = cases.iter().find(|(f, _)| *f == CubeFace::Up).unwrap().1;
            let down_color = cases.iter().find(|(f, _)| *f == CubeFace::Down).unwrap().1;
            for x in 0..out_w {
                assert_eq!(
                    eq.get_pixel(x, 0).0,
                    up_color,
                    "top pole row pixel ({x}, 0) must be the Up face color"
                );
                assert_eq!(
                    eq.get_pixel(x, out_h - 1).0,
                    down_color,
                    "bottom pole row pixel ({x}, {}) must be the Down face color",
                    out_h - 1
                );
            }
        }
    }
}
