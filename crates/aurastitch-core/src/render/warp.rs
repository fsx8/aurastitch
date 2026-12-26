use crate::types::{CameraPose, Projection};

fn fract01(mut x: f64) -> f64 {
    if !x.is_finite() {
        return 0.0;
    }
    x = x - x.floor();
    if x < 0.0 {
        x + 1.0
    } else {
        x
    }
}

fn wrap01_inclusive(x: f64) -> f64 {
    if !x.is_finite() {
        return 0.0;
    }
    if (0.0..=1.0).contains(&x) {
        x.clamp(0.0, 1.0)
    } else {
        fract01(x)
    }
}

fn projection_wraps_u(projection: Projection) -> bool {
    matches!(
        projection,
        Projection::Spherical
            | Projection::Cylindrical
            | Projection::Mercator
            | Projection::TransverseEquirectangular
            | Projection::TransverseCylindrical
            | Projection::TransverseMercator
            | Projection::Vedutismo
            | Projection::TransverseVedutismo
    )
}

fn apply_view_offsets_forward_uv(
    projection: Projection,
    u: f64,
    v: f64,
    off_u: f64,
    off_v: f64,
) -> (f64, f64) {
    let ou = if off_u.is_finite() { off_u } else { 0.0 };
    let ov = if off_v.is_finite() { off_v } else { 0.0 };
    let u = if projection_wraps_u(projection) {
        wrap01_inclusive(u + ou)
    } else {
        (u + ou).clamp(0.0, 1.0)
    };
    let v = (v + ov).clamp(0.0, 1.0);
    (u, v)
}

fn apply_view_offsets_inverse_uv(
    projection: Projection,
    u: f64,
    v: f64,
    off_u: f64,
    off_v: f64,
) -> (f64, f64) {
    let ou = if off_u.is_finite() { off_u } else { 0.0 };
    let ov = if off_v.is_finite() { off_v } else { 0.0 };
    let u = if projection_wraps_u(projection) {
        wrap01_inclusive(u - ou)
    } else {
        u - ou
    };
    let v = v - ov;
    (u, v)
}

fn clamp01_f64(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    v.clamp(0.0, 1.0)
}

fn compression_pow(compression_01: f64) -> f64 {
    // Tuned for deterministic behavior and simple UI: 0..1 → 1..4
    1.0 + 3.0 * clamp01_f64(compression_01)
}

// Exponent 1 (no compression, the default) skips `powf`: a correctly
// rounded `pow(x, 1)` is exactly `x` (checked bit-for-bit on 2e8 values), and
// this runs per output pixel in the seam solve and the render warp.
fn pow_or_identity(x: f64, p: f64) -> f64 {
    if p == 1.0 {
        x
    } else {
        powf_out_of_line(x, p)
    }
}

/// `powf` behind a real call: LLVM treats the `pow` intrinsic as
/// speculatable and hoisted it above the `p == 1.0` test (evaluating it on
/// every pixel, then selecting), which defeated the fast path. An ordinary
/// function call is not speculated.
#[inline(never)]
fn powf_out_of_line(x: f64, p: f64) -> f64 {
    x.powf(p)
}

fn t_apply_compression(t: f64, compression_01: f64) -> f64 {
    let p = compression_pow(compression_01);
    let s = if t < 0.0 { -1.0 } else { 1.0 };
    s * pow_or_identity(t.abs(), p)
}

fn t_invert_compression(n: f64, compression_01: f64) -> f64 {
    let p = compression_pow(compression_01);
    let s = if n < 0.0 { -1.0 } else { 1.0 };
    s * pow_or_identity(n.abs(), 1.0 / p)
}

fn y_max_for_aspect(base_w: u32, base_h: u32) -> f64 {
    let w = (base_w.max(1) as f64).max(1.0);
    let h = (base_h.max(1) as f64).max(1.0);
    (h / w) * std::f64::consts::PI
}

fn rot_x_90() -> nalgebra::Matrix3<f64> {
    crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(0.0, 90.0, 0.0)
}

fn rot_x_m90() -> nalgebra::Matrix3<f64> {
    crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(0.0, -90.0, 0.0)
}

fn world_dir_for_base_output_with_settings(
    projection: Projection,
    settings: &crate::panorama::ProjectionSettingsV1,
    base_w: u32,
    base_h: u32,
    x_base: u32,
    y_base: u32,
    rectilinear_hfov_deg: f64,
) -> nalgebra::Vector3<f64> {
    world_dir_for_base_output_f64_with_settings_and_offsets(
        projection,
        settings,
        base_w,
        base_h,
        x_base as f64,
        y_base as f64,
        rectilinear_hfov_deg,
        0.0,
        0.0,
    )
}

fn world_dir_for_base_output(
    projection: Projection,
    base_w: u32,
    base_h: u32,
    x_base: u32,
    y_base: u32,
    rectilinear_hfov_deg: f64,
) -> nalgebra::Vector3<f64> {
    world_dir_for_base_output_with_settings(
        projection,
        &crate::panorama::ProjectionSettingsV1::default(),
        base_w,
        base_h,
        x_base,
        y_base,
        rectilinear_hfov_deg,
    )
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
fn world_dir_for_base_output_f64_with_settings_and_offsets(
    projection: Projection,
    settings: &crate::panorama::ProjectionSettingsV1,
    base_w: u32,
    base_h: u32,
    x_base: f64,
    y_base: f64,
    rectilinear_hfov_deg: f64,
    view_offset_u: f64,
    view_offset_v: f64,
) -> nalgebra::Vector3<f64> {
    let w = (base_w.max(2) - 1) as f64;
    let h = (base_h.max(2) - 1) as f64;
    let u0 = (x_base / w).clamp(0.0, 1.0);
    let v0 = (y_base / h).clamp(0.0, 1.0);
    let (u, v) = apply_view_offsets_forward_uv(projection, u0, v0, view_offset_u, view_offset_v);

    let x_eff = u * w;
    let y_eff = v * h;
    let t = (0.5 - v) * 2.0;

    match projection {
        Projection::Spherical => {
            let lon = (u - 0.5) * std::f64::consts::TAU;
            let tn = t_apply_compression(t, settings.equirectangular_compression);
            let lat = tn * (std::f64::consts::PI * 0.5);
            let (slon, clon) = lon.sin_cos();
            let (slat, clat) = lat.sin_cos();
            nalgebra::Vector3::new(clat * slon, slat, clat * clon)
        }
        Projection::Cylindrical => {
            let lon = (u - 0.5) * std::f64::consts::TAU;
            let tn = t_apply_compression(t, settings.cylindrical_compression);
            let yv = tn * y_max_for_aspect(base_w, base_h);
            let (slon, clon) = lon.sin_cos();
            nalgebra::Vector3::new(slon, yv, clon)
        }
        Projection::Mercator => {
            let lon = (u - 0.5) * std::f64::consts::TAU;
            let tn = t_apply_compression(t, settings.mercator_compression);
            let yv = tn * y_max_for_aspect(base_w, base_h);
            let lat = 2.0 * (yv.exp()).atan() - (std::f64::consts::PI * 0.5);
            let (slon, clon) = lon.sin_cos();
            let (slat, clat) = lat.sin_cos();
            nalgebra::Vector3::new(clat * slon, slat, clat * clon)
        }
        Projection::TransverseEquirectangular => {
            let r = rot_x_90();
            let d = world_dir_for_base_output_f64_with_settings_and_offsets(
                Projection::Spherical,
                settings,
                base_w,
                base_h,
                x_eff,
                y_eff,
                rectilinear_hfov_deg,
                0.0,
                0.0,
            );
            r.transpose() * d
        }
        Projection::TransverseCylindrical => {
            let r = rot_x_90();
            let d = world_dir_for_base_output_f64_with_settings_and_offsets(
                Projection::Cylindrical,
                settings,
                base_w,
                base_h,
                x_eff,
                y_eff,
                rectilinear_hfov_deg,
                0.0,
                0.0,
            );
            r.transpose() * d
        }
        Projection::TransverseMercator => {
            let r = rot_x_90();
            let d = world_dir_for_base_output_f64_with_settings_and_offsets(
                Projection::Mercator,
                settings,
                base_w,
                base_h,
                x_eff,
                y_eff,
                rectilinear_hfov_deg,
                0.0,
                0.0,
            );
            r.transpose() * d
        }
        Projection::Rectilinear => {
            let hfov = rectilinear_hfov_deg.to_radians();
            let tan_half_h = (hfov * 0.5).tan();
            let aspect = (base_h.max(1) as f64) / (base_w.max(1) as f64);
            let tan_half_v = tan_half_h * aspect;

            let nx = (u - 0.5) * 2.0;
            let ny = (0.5 - v) * 2.0;
            nalgebra::Vector3::new(nx * tan_half_h, ny * tan_half_v, 1.0)
        }
        Projection::CircularFisheye | Projection::FullframeFisheye => {
            let cx = (base_w.max(1) as f64 - 1.0) * 0.5;
            let cy = (base_h.max(1) as f64 - 1.0) * 0.5;
            let dx = x_eff - cx;
            let dy = y_eff - cy;

            let r_px = match projection {
                Projection::CircularFisheye => (base_w.min(base_h).max(1) as f64 - 1.0) * 0.5,
                _ => {
                    let rx = (base_w.max(1) as f64 - 1.0) * 0.5;
                    let ry = (base_h.max(1) as f64 - 1.0) * 0.5;
                    (rx * rx + ry * ry).sqrt().max(1e-9)
                }
            }
            .max(1e-9);

            let x = dx / r_px;
            let y = -dy / r_px;
            let r = (x * x + y * y).sqrt();
            let theta = r * (std::f64::consts::PI * 0.5);
            if r <= 1e-12 {
                return nalgebra::Vector3::new(0.0, 0.0, 1.0);
            }
            let (st, ct) = theta.sin_cos();
            nalgebra::Vector3::new(st * (x / r), st * (y / r), ct)
        }
        Projection::Stereographic => {
            let aspect = (base_h.max(1) as f64) / (base_w.max(1) as f64);
            let nx = (u - 0.5) * 2.0;
            let ny = (0.5 - v) * 2.0;
            let x = nx;
            let y = ny * aspect;
            let s2 = x * x + y * y;
            let denom = 1.0 + s2;
            nalgebra::Vector3::new(2.0 * x / denom, 2.0 * y / denom, (1.0 - s2) / denom)
        }
        Projection::StereographicDown => {
            let r = rot_x_90();
            let d = world_dir_for_base_output_f64_with_settings_and_offsets(
                Projection::Stereographic,
                settings,
                base_w,
                base_h,
                x_eff,
                y_eff,
                rectilinear_hfov_deg,
                0.0,
                0.0,
            );
            r * d
        }
        Projection::Vedutismo | Projection::TransverseVedutismo => {
            let r = if projection == Projection::TransverseVedutismo {
                Some(rot_x_90())
            } else {
                None
            };
            let aspect = (base_h.max(1) as f64) / (base_w.max(1) as f64);
            let nx = (u - 0.5) * 2.0;
            let ny = (0.5 - v) * 2.0;
            let x = nx;
            let y = ny * aspect;

            let d = 4.0 * clamp01_f64(settings.vedutismo_compression);
            let s = x * x + y * y;
            let disc = 1.0 + s * (1.0 - d * d);
            let sqrt_disc = disc.max(0.0).sqrt();
            let z = (-s * d + sqrt_disc) / (s + 1.0);
            let denom = (d + z).max(1e-12);
            let v = nalgebra::Vector3::new(x * denom, y * denom, z);
            if let Some(r) = r {
                r.transpose() * v
            } else {
                v
            }
        }
    }
}

fn world_dir_for_base_output_f64_with_settings(
    projection: Projection,
    settings: &crate::panorama::ProjectionSettingsV1,
    base_w: u32,
    base_h: u32,
    x_base: f64,
    y_base: f64,
    rectilinear_hfov_deg: f64,
) -> nalgebra::Vector3<f64> {
    world_dir_for_base_output_f64_with_settings_and_offsets(
        projection,
        settings,
        base_w,
        base_h,
        x_base,
        y_base,
        rectilinear_hfov_deg,
        0.0,
        0.0,
    )
}

fn world_dir_for_base_output_f64(
    projection: Projection,
    base_w: u32,
    base_h: u32,
    x_base: f64,
    y_base: f64,
    rectilinear_hfov_deg: f64,
) -> nalgebra::Vector3<f64> {
    world_dir_for_base_output_f64_with_settings(
        projection,
        &crate::panorama::ProjectionSettingsV1::default(),
        base_w,
        base_h,
        x_base,
        y_base,
        rectilinear_hfov_deg,
    )
}

pub fn bearing_from_pixel_for_projection(
    projection: Projection,
    base_w: u32,
    base_h: u32,
    wdir_view: nalgebra::Vector3<f64>,
    rectilinear_hfov_deg: f64,
) -> Option<(f64, f64)> {
    bearing_from_pixel_for_projection_with_settings(
        projection,
        &crate::panorama::ProjectionSettingsV1::default(),
        base_w,
        base_h,
        wdir_view,
        rectilinear_hfov_deg,
    )
}

pub fn bearing_from_pixel_for_editor_base(
    editor: &crate::panorama::EditorState,
    wdir_view: nalgebra::Vector3<f64>,
) -> Option<(f64, f64)> {
    let (base_w, base_h) = editor.base_size();
    let rect_hfov = editor.rectilinear_hfov_deg_or_default();
    let settings = editor.projection_settings_clamped();
    bearing_from_pixel_for_projection_with_settings_and_offsets(
        editor.projection,
        &settings,
        base_w,
        base_h,
        wdir_view,
        rect_hfov,
        editor.view_offset_u,
        editor.view_offset_v,
    )
}

fn bearing_from_pixel_for_projection_with_settings(
    projection: Projection,
    settings: &crate::panorama::ProjectionSettingsV1,
    base_w: u32,
    base_h: u32,
    wdir_view: nalgebra::Vector3<f64>,
    rectilinear_hfov_deg: f64,
) -> Option<(f64, f64)> {
    bearing_from_pixel_for_projection_with_settings_and_offsets(
        projection,
        settings,
        base_w,
        base_h,
        wdir_view,
        rectilinear_hfov_deg,
        0.0,
        0.0,
    )
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
fn bearing_from_pixel_for_projection_with_settings_and_offsets(
    projection: Projection,
    settings: &crate::panorama::ProjectionSettingsV1,
    base_w: u32,
    base_h: u32,
    wdir_view: nalgebra::Vector3<f64>,
    rectilinear_hfov_deg: f64,
    view_offset_u: f64,
    view_offset_v: f64,
) -> Option<(f64, f64)> {
    let w = (base_w.max(2) - 1) as f64;
    let h = (base_h.max(2) - 1) as f64;

    let finish_uv = |u_raw: f64, v_raw: f64| {
        let (u0, v0) =
            apply_view_offsets_inverse_uv(projection, u_raw, v_raw, view_offset_u, view_offset_v);
        Some((u0 * w, v0 * h))
    };

    match projection {
        Projection::Spherical => {
            let lon = wdir_view.x.atan2(wdir_view.z);
            let lat = (wdir_view.y / wdir_view.norm()).asin();
            let u = lon / std::f64::consts::TAU + 0.5;
            let lat_norm = (lat / (std::f64::consts::PI * 0.5)).clamp(-1.0, 1.0);
            let t = t_invert_compression(lat_norm, settings.equirectangular_compression);
            let v = 0.5 - t * 0.5;
            finish_uv(u, v)
        }
        Projection::Cylindrical => {
            let lon = wdir_view.x.atan2(wdir_view.z);
            let denom = (wdir_view.x * wdir_view.x + wdir_view.z * wdir_view.z).sqrt();
            if denom <= 1e-12 {
                return None;
            }
            let yv = wdir_view.y / denom;
            let y_max = y_max_for_aspect(base_w, base_h);
            let y_norm = (yv / y_max).clamp(-1.0, 1.0);
            let t = t_invert_compression(y_norm, settings.cylindrical_compression);
            let u = lon / std::f64::consts::TAU + 0.5;
            let v = 0.5 - t * 0.5;
            finish_uv(u, v)
        }
        Projection::Mercator => {
            let lon = wdir_view.x.atan2(wdir_view.z);
            let lat = (wdir_view.y / wdir_view.norm()).asin();
            let t_lat = (std::f64::consts::PI * 0.25 + lat * 0.5).tan();
            if t_lat <= 0.0 {
                return None;
            }
            let yv = t_lat.ln();
            let y_max = y_max_for_aspect(base_w, base_h);
            let y_norm = (yv / y_max).clamp(-1.0, 1.0);
            let t = t_invert_compression(y_norm, settings.mercator_compression);
            let u = lon / std::f64::consts::TAU + 0.5;
            let v = 0.5 - t * 0.5;
            finish_uv(u, v)
        }
        Projection::TransverseEquirectangular => {
            let r = rot_x_90();
            let wdir = r * wdir_view;
            bearing_from_pixel_for_projection_with_settings_and_offsets(
                Projection::Spherical,
                settings,
                base_w,
                base_h,
                wdir,
                rectilinear_hfov_deg,
                view_offset_u,
                view_offset_v,
            )
        }
        Projection::TransverseCylindrical => {
            let r = rot_x_90();
            let wdir = r * wdir_view;
            bearing_from_pixel_for_projection_with_settings_and_offsets(
                Projection::Cylindrical,
                settings,
                base_w,
                base_h,
                wdir,
                rectilinear_hfov_deg,
                view_offset_u,
                view_offset_v,
            )
        }
        Projection::TransverseMercator => {
            let r = rot_x_90();
            let wdir = r * wdir_view;
            bearing_from_pixel_for_projection_with_settings_and_offsets(
                Projection::Mercator,
                settings,
                base_w,
                base_h,
                wdir,
                rectilinear_hfov_deg,
                view_offset_u,
                view_offset_v,
            )
        }
        Projection::Rectilinear => {
            if wdir_view.z <= 1e-9 {
                return None;
            }
            let hfov = rectilinear_hfov_deg.to_radians();
            let tan_half_h = (hfov * 0.5).tan();
            let aspect = (base_h.max(1) as f64) / (base_w.max(1) as f64);
            let tan_half_v = tan_half_h * aspect;

            let nx = wdir_view.x / (wdir_view.z * tan_half_h);
            let ny = wdir_view.y / (wdir_view.z * tan_half_v);
            let u = nx * 0.5 + 0.5;
            let v = 0.5 - ny * 0.5;
            finish_uv(u, v)
        }
        Projection::CircularFisheye | Projection::FullframeFisheye => {
            let d = if wdir_view.norm_squared() > 0.0 {
                wdir_view.normalize()
            } else {
                return None;
            };
            let theta = d.z.clamp(-1.0, 1.0).acos();
            let r = theta / (std::f64::consts::PI * 0.5);
            let s = (d.x * d.x + d.y * d.y).sqrt();
            if s <= 1e-12 {
                return finish_uv(0.5, 0.5);
            }
            let x = (d.x / s) * r;
            let y = (d.y / s) * r;

            let r_px = match projection {
                Projection::CircularFisheye => (base_w.min(base_h).max(1) as f64 - 1.0) * 0.5,
                _ => {
                    let rx = (base_w.max(1) as f64 - 1.0) * 0.5;
                    let ry = (base_h.max(1) as f64 - 1.0) * 0.5;
                    (rx * rx + ry * ry).sqrt().max(1e-9)
                }
            }
            .max(1e-9);

            let cx = 0.5;
            let cy = 0.5;
            let u = cx + (x * r_px) / w;
            let v = cy - (y * r_px) / h;
            finish_uv(u, v)
        }
        Projection::Stereographic => {
            let d = if wdir_view.norm_squared() > 0.0 {
                wdir_view.normalize()
            } else {
                return None;
            };
            if (1.0 + d.z) <= 1e-12 {
                return None;
            }
            let x = d.x / (1.0 + d.z);
            let y = d.y / (1.0 + d.z);
            let aspect = (base_h.max(1) as f64) / (base_w.max(1) as f64);
            let nx = x;
            let ny = y / aspect;
            let u = nx * 0.5 + 0.5;
            let v = 0.5 - ny * 0.5;
            finish_uv(u, v)
        }
        Projection::StereographicDown => {
            let r = rot_x_m90();
            let wdir = r * wdir_view;
            bearing_from_pixel_for_projection_with_settings_and_offsets(
                Projection::Stereographic,
                settings,
                base_w,
                base_h,
                wdir,
                rectilinear_hfov_deg,
                view_offset_u,
                view_offset_v,
            )
        }
        Projection::Vedutismo | Projection::TransverseVedutismo => {
            let r = if projection == Projection::TransverseVedutismo {
                Some(rot_x_90())
            } else {
                None
            };
            let mut d = wdir_view;
            if let Some(r) = r {
                d = r * d;
            }
            if d.norm_squared() <= 0.0 {
                return None;
            }
            d = d.normalize();

            let dist = 4.0 * clamp01_f64(settings.vedutismo_compression);
            let denom = dist + d.z;
            if denom <= 1e-12 {
                return None;
            }
            let x = d.x / denom;
            let y = d.y / denom;
            let aspect = (base_h.max(1) as f64) / (base_w.max(1) as f64);
            let nx = x;
            let ny = y / aspect;
            let u = nx * 0.5 + 0.5;
            let v = 0.5 - ny * 0.5;
            finish_uv(u, v)
        }
    }
}

pub fn world_direction_for_output(
    projection: Projection,
    out_w: u32,
    out_h: u32,
    x: u32,
    y: u32,
) -> nalgebra::Vector3<f64> {
    world_dir_for_base_output(projection, out_w, out_h, x, y, 90.0).normalize()
}

pub fn world_direction_for_output_f64(
    projection: Projection,
    out_w: u32,
    out_h: u32,
    x: f64,
    y: f64,
) -> nalgebra::Vector3<f64> {
    world_dir_for_base_output_f64(projection, out_w, out_h, x, y, 90.0).normalize()
}

pub fn world_direction_for_output_with_editor(
    editor: &crate::panorama::EditorState,
    global_rot_inv: &nalgebra::Matrix3<f64>,
    x_out: u32,
    y_out: u32,
) -> nalgebra::Vector3<f64> {
    let (base_w, base_h) = editor.base_size();
    let (off_x, off_y) = editor.crop_offset();
    let x_base = x_out.saturating_add(off_x);
    let y_base = y_out.saturating_add(off_y);
    let rect_hfov = editor.rectilinear_hfov_deg_or_default();
    let settings = editor.projection_settings_clamped();
    let settings_inactive = settings.equirectangular_compression == 0.0
        && settings.cylindrical_compression == 0.0
        && settings.mercator_compression == 0.0
        && settings.vedutismo_compression == 0.0;

    if editor.global_yaw_deg == 0.0
        && editor.global_pitch_deg == 0.0
        && editor.global_roll_deg == 0.0
        && editor.view_offset_u == 0.0
        && editor.view_offset_v == 0.0
        && editor.crop_rect.is_none()
        && (x_base, y_base) == (x_out, y_out)
        && editor.projection != Projection::Rectilinear
        && settings_inactive
    {
        // Preserve legacy bit-for-bit behavior when the editor is effectively inactive.
        return world_direction_for_output(editor.projection, base_w, base_h, x_out, y_out);
    }

    let wdir_view = world_dir_for_base_output_f64_with_settings_and_offsets(
        editor.projection,
        &settings,
        base_w,
        base_h,
        x_base as f64,
        y_base as f64,
        rect_hfov,
        editor.view_offset_u,
        editor.view_offset_v,
    );
    (global_rot_inv * wdir_view).normalize()
}

pub fn world_direction_for_output_with_editor_f64(
    editor: &crate::panorama::EditorState,
    global_rot_inv: &nalgebra::Matrix3<f64>,
    x_out: f64,
    y_out: f64,
) -> nalgebra::Vector3<f64> {
    let (base_w, base_h) = editor.base_size();
    let (off_x, off_y) = editor.crop_offset();
    let x_base = x_out + (off_x as f64);
    let y_base = y_out + (off_y as f64);
    let rect_hfov = editor.rectilinear_hfov_deg_or_default();
    let settings = editor.projection_settings_clamped();

    let wdir_view = world_dir_for_base_output_f64_with_settings_and_offsets(
        editor.projection,
        &settings,
        base_w,
        base_h,
        x_base,
        y_base,
        rect_hfov,
        editor.view_offset_u,
        editor.view_offset_v,
    );
    (global_rot_inv * wdir_view).normalize()
}

pub fn camera_rotation_matrix(cam: &CameraPose) -> nalgebra::Matrix3<f64> {
    nalgebra::Matrix3::new(
        cam.rotation[0][0],
        cam.rotation[0][1],
        cam.rotation[0][2],
        cam.rotation[1][0],
        cam.rotation[1][1],
        cam.rotation[1][2],
        cam.rotation[2][0],
        cam.rotation[2][1],
        cam.rotation[2][2],
    )
}

pub fn project_world_dir_to_pixel(
    rot_world_from_cam: &nalgebra::Matrix3<f64>,
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
    wdir: nalgebra::Vector3<f64>,
    plane_axis: &str,
) -> Option<(f64, f64)> {
    project_world_ray_to_pixel(
        rot_world_from_cam,
        cam,
        img_w,
        img_h,
        nalgebra::Vector3::zeros(),
        wdir,
        plane_axis,
    )
}

/// Project a world-space RAY (origin + direction) into a camera's pixel
/// coordinates under the viewpoint-correction model: the ray intersects the
/// flat viewpoint plane at `plane_axis == +1`, and that intersection point is
/// projected through the camera (with its own translation).
///
/// A zero origin delegates to the exact historical direction projection, so
/// translation-free sampling is bit-identical to projecting the direction
/// alone. Photometric correspondence rays start at the source camera's
/// position, not at the world origin.
pub fn project_world_ray_to_pixel(
    rot_world_from_cam: &nalgebra::Matrix3<f64>,
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
    ray_origin: nalgebra::Vector3<f64>,
    ray_dir: nalgebra::Vector3<f64>,
    plane_axis: &str,
) -> Option<(f64, f64)> {
    if ray_origin == nalgebra::Vector3::zeros() {
        return project_world_dir_from_origin(
            rot_world_from_cam,
            cam,
            img_w,
            img_h,
            ray_dir,
            plane_axis,
        );
    }
    let (origin_axis, dir_axis) = match plane_axis {
        "x" => (ray_origin.x, ray_dir.x),
        "y" => (ray_origin.y, ray_dir.y),
        _ => (ray_origin.z, ray_dir.z),
    };
    if dir_axis.abs() < 1e-6 {
        // Ray parallel to the viewpoint plane: it never crosses axis == +1.
        return None;
    }
    let s = (1.0 - origin_axis) / dir_axis;
    if s <= 0.0 {
        // The plane crossing lies behind the ray origin.
        return None;
    }
    let p_world = ray_origin + ray_dir * s;
    let rot_t = rot_world_from_cam.transpose();
    let p_cam = if let Some(t_arr) = cam.translation {
        let t = nalgebra::Vector3::new(t_arr[0], t_arr[1], t_arr[2]);
        rot_t * (p_world - t)
    } else {
        rot_t * p_world
    };
    if p_cam.z <= 1e-9 {
        return None;
    }
    if img_w == 0 || img_h == 0 {
        return None;
    }
    project_cam_vector_to_pixel(cam, img_w, img_h, p_cam)
}

/// Shared focal/principal-point projection of a camera-frame direction (the
/// verbatim tail of the historical direction projection; both the direction
/// and the ray projections funnel into it).
fn project_cam_vector_to_pixel(
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
    v: nalgebra::Vector3<f64>,
) -> Option<(f64, f64)> {
    project_cam_vector_unbounded(cam, img_w, img_h, v)
        .filter(|&(sx, sy)| pixel_in_image_bounds(img_w, img_h, sx, sy))
}

/// [`project_cam_vector_to_pixel`] without the image-bounds test: the
/// continuous source coordinate, also outside the frame (`None` only where
/// the lens model has no projection). The coarse-grid render warp
/// interpolates these and bounds-tests each interpolated pixel.
fn project_cam_vector_unbounded(
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
    v: nalgebra::Vector3<f64>,
) -> Option<(f64, f64)> {
    if img_w == 0 || img_h == 0 {
        return None;
    }
    // Camera frame here is y-up (matching the solver world, see
    // `lens::bearing_from_pixel_yup`); the lens model and the pinhole formula
    // work in image pixels (y down), so the camera y is negated at this
    // boundary. Skipping the negation mirrors the rendered panorama.
    let (sx, sy) = if let Some(p) = cam.lens.as_ref() {
        crate::lens::project_bearing_to_pixel(p, nalgebra::Vector3::new(v.x, -v.y, v.z))?
    } else {
        let f = cam.focal_length_px;
        if !f.is_finite() || f <= 0.0 {
            return None;
        }
        let cx = (img_w as f64 - 1.0) * 0.5;
        let cy = (img_h as f64 - 1.0) * 0.5;
        (cx + f * (v.x / v.z), cy - f * (v.y / v.z))
    };
    Some((sx, sy))
}

/// `true` when `(sx, sy)` lies inside the image's pixel-center extent: the
/// bounds test every bounded projection applies to its result.
#[inline]
pub fn pixel_in_image_bounds(img_w: u32, img_h: u32, sx: f64, sy: f64) -> bool {
    !(sx < 0.0 || sy < 0.0 || sx > (img_w - 1) as f64 || sy > (img_h - 1) as f64)
}

/// The historical direction projection (ray from the world origin along
/// `wdir`): kept verbatim so zero-origin callers reproduce the exact
/// pre-existing arithmetic (byte-identical zero-translation contract).
fn project_world_dir_from_origin(
    rot_world_from_cam: &nalgebra::Matrix3<f64>,
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
    wdir: nalgebra::Vector3<f64>,
    plane_axis: &str,
) -> Option<(f64, f64)> {
    let v = camera_vector_from_origin(rot_world_from_cam, cam, img_w, img_h, wdir, plane_axis)?;
    project_cam_vector_to_pixel(cam, img_w, img_h, v)
}

/// [`project_world_dir_to_pixel`] without the final image-bounds test (see
/// [`project_cam_vector_unbounded`]). Same arithmetic, so a result inside
/// the bounds equals the bounded projection bit for bit.
pub fn project_world_dir_to_pixel_unbounded(
    rot_world_from_cam: &nalgebra::Matrix3<f64>,
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
    wdir: nalgebra::Vector3<f64>,
    plane_axis: &str,
) -> Option<(f64, f64)> {
    let v = camera_vector_from_origin(rot_world_from_cam, cam, img_w, img_h, wdir, plane_axis)?;
    project_cam_vector_unbounded(cam, img_w, img_h, v)
}

/// The camera-frame vector of the historical direction projection (shared
/// head of the bounded and unbounded variants).
fn camera_vector_from_origin(
    rot_world_from_cam: &nalgebra::Matrix3<f64>,
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
    wdir: nalgebra::Vector3<f64>,
    plane_axis: &str,
) -> Option<nalgebra::Vector3<f64>> {
    let v = if let Some(t_arr) = cam.translation {
        let t = nalgebra::Vector3::new(t_arr[0], t_arr[1], t_arr[2]);
        // Viewpoint correction: assume points are on a flat surface.

        let (axis_val, _t_val) = match plane_axis {
            "x" => (wdir.x, t.x),
            "y" => (wdir.y, t.y),
            _ => (wdir.z, t.z),
        };

        if axis_val.abs() < 1e-6 {
            return None;
        }
        let lambda = 1.0 / axis_val;
        if lambda <= 0.0 {
            return None;
        }
        let p_world = wdir * lambda;
        let p_cam = rot_world_from_cam.transpose() * (p_world - t);
        if p_cam.z <= 1e-9 {
            return None;
        }
        p_cam
    } else {
        let r_cw = rot_world_from_cam.transpose();
        let v = r_cw * wdir;
        if v.z <= 1e-9 {
            return None;
        }
        v
    };

    if img_w == 0 || img_h == 0 {
        return None;
    }
    Some(v)
}

pub fn sample_bilinear_rgba8(img: &image::RgbaImage, x: f64, y: f64) -> [f64; 3] {
    let w = img.width() as f64;
    let h = img.height() as f64;
    if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
        return [0.0, 0.0, 0.0];
    }
    let x0 = x.floor();
    let y0 = y.floor();
    let x1 = (x0 + 1.0).min(w - 1.0);
    let y1 = (y0 + 1.0).min(h - 1.0);
    let tx = x - x0;
    let ty = y - y0;

    let p00 = img.get_pixel(x0 as u32, y0 as u32).0;
    let p10 = img.get_pixel(x1 as u32, y0 as u32).0;
    let p01 = img.get_pixel(x0 as u32, y1 as u32).0;
    let p11 = img.get_pixel(x1 as u32, y1 as u32).0;

    let lerp = |a: f64, b: f64, t: f64| a * (1.0 - t) + b * t;
    let mut out = [0.0f64; 3];
    for c in 0..3 {
        let a0 = lerp(p00[c] as f64, p10[c] as f64, tx);
        let a1 = lerp(p01[c] as f64, p11[c] as f64, tx);
        out[c] = lerp(a0, a1, ty);
    }
    out
}

pub fn feather_weight(img_w: u32, img_h: u32, x: f64, y: f64) -> f64 {
    if img_w == 0 || img_h == 0 {
        return 0.0;
    }
    let dx = x.min((img_w - 1) as f64 - x).max(0.0);
    let dy = y.min((img_h - 1) as f64 - y).max(0.0);
    let d = dx.min(dy);
    // Normalize to [0, 1] with a soft edge of ~32px (clamped for tiny images).
    let edge = 32.0f64
        .min(((img_w.min(img_h)).saturating_sub(1)) as f64 * 0.5)
        .max(1.0);
    (d / edge).clamp(0.0, 1.0)
}

/// Compute the camera-local bearing vector for a pixel coordinate using a pinhole model.
///
/// Returns a unit vector in the camera's local coordinate frame pointing toward the
/// given pixel position. The camera center is at (w-1)/2, (h-1)/2.
pub fn bearing_from_pixel(
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
    x_px: f64,
    y_px: f64,
) -> Result<nalgebra::Vector3<f64>, crate::Error> {
    if img_w == 0 || img_h == 0 {
        return Err(crate::Error::InvalidControlPoints {
            message: "image size must be non-zero".to_string(),
        });
    }
    if let Some(p) = cam.lens.as_ref() {
        let v = crate::lens::bearing_from_pixel(p, x_px, y_px).ok_or_else(|| {
            crate::Error::InvalidControlPoints {
                message: "invalid lens-bearing".to_string(),
            }
        })?;
        Ok(nalgebra::Vector3::new(v.x, -v.y, v.z))
    } else {
        let f = cam.focal_length_px;
        if !f.is_finite() || f <= 0.0 {
            return Err(crate::Error::InvalidControlPoints {
                message: format!("invalid focal length: {f}"),
            });
        }
        let cx = (img_w as f64 - 1.0) * 0.5;
        let cy = (img_h as f64 - 1.0) * 0.5;
        let x = (x_px - cx) / f;
        let y = (cy - y_px) / f;
        let v = nalgebra::Vector3::new(x, y, 1.0);
        let n = v.norm();
        if !n.is_finite() || n <= 0.0 {
            return Err(crate::Error::InvalidControlPoints {
                message: "invalid bearing vector".to_string(),
            });
        }
        Ok(v / n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Orientation guard for the source-sampling boundary: with an identity
    /// (level, forward-facing) camera, a world direction pointing ABOVE the
    /// horizon must sample the TOP half of the source image, and the top row
    /// of the source must project to a world direction above the horizon.
    /// Regression for the engine-wide vertical flip (sky rendered at the
    /// panorama bottom) that the water-reflection scenes masked.
    #[test]
    fn world_up_samples_source_top_for_identity_camera() {
        let (w, h) = (400u32, 300u32);
        let cam = CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 500.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let rot = nalgebra::Matrix3::identity();

        // 10° above the horizon, straight ahead (within the pinhole FOV).
        let a = 10f64.to_radians();
        let up_dir = nalgebra::Vector3::new(0.0, a.sin(), a.cos());
        let (_, sy) = project_world_dir_to_pixel(&rot, &cam, w, h, up_dir, "z")
            .expect("upward direction must project into the image");
        assert!(
            sy < h as f64 * 0.5,
            "world-up must sample the source TOP half; got sy={sy} on h={h}"
        );

        // Inverse: the image's top-center pixel points above the horizon.
        let b = bearing_from_pixel(&cam, w, h, w as f64 / 2.0, 0.0).unwrap();
        assert!(
            b.y > 0.0,
            "source top row must bear above the horizon (y-up world); got y={}",
            b.y
        );
    }

    /// Editor picking (canvas pixel -> world direction) and rendering (world
    /// direction -> canvas pixel) must be exact inverses for every projection,
    /// including the fisheye ones. Regression guard for the forward/inverse
    /// center-convention drift class (~0.5 px offsets).
    #[test]
    fn canvas_pixel_to_direction_roundtrips_for_all_projections() {
        let (w, h) = (200u32, 150u32);
        let projections = [
            Projection::Spherical,
            Projection::Rectilinear,
            Projection::CircularFisheye,
            Projection::FullframeFisheye,
            Projection::Cylindrical,
            Projection::Mercator,
            Projection::Stereographic,
        ];
        for proj in projections {
            for x in [10u32, 50, 99, 100, 150, 190] {
                for y in [10u32, 40, 74, 75, 110, 140] {
                    let d = world_direction_for_output(proj, w, h, x, y);
                    let Some((sx, sy)) = bearing_from_pixel_for_projection(proj, w, h, d, 90.0)
                    else {
                        panic!("{proj:?}: direction for ({x},{y}) failed to project back");
                    };
                    let dx = (sx - x as f64).abs();
                    let dy = (sy - y as f64).abs();
                    assert!(
                        dx < 1e-6 && dy < 1e-6,
                        "{proj:?}: ({x},{y}) roundtripped to ({sx},{sy})"
                    );
                }
            }
        }
    }

    /// Camera-space counterpart: `bearing_from_pixel` (image pixel -> camera
    /// bearing) and `project_world_dir_to_pixel` (bearing -> image pixel) must
    /// agree on the principal point ((w-1)/2 convention) for the pinhole path.
    #[test]
    fn camera_pixel_to_bearing_roundtrips_pinhole() {
        let (w, h) = (200u32, 150u32);
        let cam = CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 100.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let rot = nalgebra::Matrix3::identity();
        for x in [10u32, 50, 99, 100, 150, 190] {
            for y in [10u32, 40, 74, 75, 110, 140] {
                let b = bearing_from_pixel(&cam, w, h, x as f64, y as f64).unwrap();
                let Some((sx, sy)) = project_world_dir_to_pixel(&rot, &cam, w, h, b, "z") else {
                    panic!("bearing for ({x},{y}) failed to project back");
                };
                assert!(
                    (sx - x as f64).abs() < 1e-9 && (sy - y as f64).abs() < 1e-9,
                    "({x},{y}) roundtripped to ({sx},{sy})"
                );
            }
        }
    }
}
