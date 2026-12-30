//! Non-DNG RAW formats through `rawler` (LGPL-2.1). DNG never comes here: it
//! decodes through `raw::dng`. This module is the only user of `rawler`.

use std::path::Path;
use std::sync::Arc;

use rawler::decoders::RawDecodeParams;
use rawler::imgop::xyz::Illuminant;
use rawler::rawsource::RawSource;

use super::sensor::{Cfa, Orientation, SensorData, SensorImage};

fn orientation(o: rawler::Orientation) -> Orientation {
    use rawler::Orientation as R;
    match o {
        R::Normal => Orientation::Normal,
        R::HorizontalFlip => Orientation::HorizontalFlip,
        R::Rotate180 => Orientation::Rotate180,
        R::VerticalFlip => Orientation::VerticalFlip,
        R::Transpose => Orientation::Transpose,
        R::Rotate90 => Orientation::Rotate90,
        R::Transverse => Orientation::Transverse,
        R::Rotate270 => Orientation::Rotate270,
        R::Unknown => Orientation::Unknown,
    }
}

fn round_u16(v: f32) -> u16 {
    if !v.is_finite() || v <= 0.0 {
        0
    } else if v >= u16::MAX as f32 {
        u16::MAX
    } else {
        v.round() as u16
    }
}

fn clamp_u16(v: u32) -> u16 {
    v.min(u32::from(u16::MAX)) as u16
}

fn extract_cfa(raw: &rawler::RawImage) -> Cfa {
    match &raw.photometric {
        rawler::rawimage::RawPhotometricInterpretation::Cfa(cfg)
            if cfg.cfa.width > 0 && cfg.cfa.height > 0 =>
        {
            let colors: Vec<u8> = (0..cfg.cfa.height)
                .flat_map(|r| (0..cfg.cfa.width).map(move |c| (r, c)))
                .map(|(r, c)| cfg.cfa.color_at(r, c) as u8)
                .collect();
            Cfa::from_pattern(cfg.cfa.width, cfg.cfa.height, &colors).unwrap_or_else(Cfa::none)
        }
        _ => Cfa::none(),
    }
}

/// Map `rawler::BlackLevel` (which may be a single scalar, per-component RGB,
/// or a spatial 2D CFA tile) into `SensorImage`'s RGBE `[u16; 4]` order.
fn extract_blacklevels(raw: &rawler::RawImage, cfa: &Cfa) -> [u16; 4] {
    let bl = &raw.blacklevel;
    if bl.levels.is_empty() {
        return [0; 4];
    }
    if bl.levels.len() == 1 {
        return [round_u16(bl.levels[0].as_f32()); 4];
    }
    if raw.cpp == 3 && bl.levels.len() >= 3 {
        return [
            round_u16(bl.levels[0].as_f32()),
            round_u16(bl.levels[1].as_f32()),
            round_u16(bl.levels[2].as_f32()),
            0,
        ];
    }
    if bl.cpp == 1
        && bl.width > 0
        && bl.height > 0
        && bl.levels.len() == bl.width * bl.height
        && cfa.width > 0
    {
        let mut sums = [0.0f64; 4];
        let mut counts = [0u32; 4];
        for r in 0..bl.height {
            for c in 0..bl.width {
                let color = cfa.color_at(r, c).min(3);
                sums[color] += f64::from(bl.levels[r * bl.width + c].as_f32());
                counts[color] += 1;
            }
        }
        let fallback = round_u16(bl.levels[0].as_f32());
        return std::array::from_fn(|color| {
            if counts[color] > 0 {
                round_u16((sums[color] / f64::from(counts[color])) as f32)
            } else {
                fallback
            }
        });
    }
    if bl.levels.len() >= 4 {
        return [
            round_u16(bl.levels[0].as_f32()),
            round_u16(bl.levels[1].as_f32()),
            round_u16(bl.levels[2].as_f32()),
            round_u16(bl.levels[3].as_f32()),
        ];
    }
    [round_u16(bl.levels[0].as_f32()); 4]
}

/// Map `rawler::WhiteLevel` into `SensorImage`'s RGBE `[u16; 4]` order.
fn extract_whitelevels(raw: &rawler::RawImage, cfa: &Cfa) -> [u16; 4] {
    let wl = &raw.whitelevel.0;
    if wl.is_empty() {
        return [u16::MAX; 4];
    }
    if wl.len() == 1 {
        return [clamp_u16(wl[0]); 4];
    }
    if raw.cpp == 3 && wl.len() >= 3 {
        return [clamp_u16(wl[0]), clamp_u16(wl[1]), clamp_u16(wl[2]), 0];
    }
    if wl.len() == 4 && cfa.width == 2 && cfa.height == 2 {
        let mut sums = [0u64; 4];
        let mut counts = [0u64; 4];
        for r in 0..2 {
            for c in 0..2 {
                let color = cfa.color_at(r, c).min(3);
                sums[color] += u64::from(wl[r * 2 + c]);
                counts[color] += 1;
            }
        }
        let fallback = clamp_u16(wl[0]);
        return std::array::from_fn(|color| {
            sums[color]
                .checked_div(counts[color])
                .map_or(fallback, |avg| clamp_u16(avg as u32))
        });
    }
    if wl.len() >= 4 {
        return [
            clamp_u16(wl[0]),
            clamp_u16(wl[1]),
            clamp_u16(wl[2]),
            clamp_u16(wl[3]),
        ];
    }
    [clamp_u16(wl[0]); 4]
}

fn extract_xyz_to_cam(raw: &rawler::RawImage) -> [[f32; 3]; 4] {
    let flat = raw
        .color_matrix_find_first([
            Illuminant::D65,
            Illuminant::Daylight,
            Illuminant::D55,
            Illuminant::D50,
            Illuminant::FineWeather,
            Illuminant::A,
        ])
        .map(|(_, matrix)| matrix)
        .or_else(|| raw.color_matrix.values().next().cloned());

    if let Some(flat) = flat {
        if flat.len() >= 9 {
            let mut m = [[0.0f32; 3]; 4];
            let rows = (flat.len() / 3).min(4);
            for (r, row) in m.iter_mut().take(rows).enumerate() {
                for (c, slot) in row.iter_mut().enumerate() {
                    *slot = flat[r * 3 + c];
                }
            }
            return m;
        }
    }
    raw.xyz_to_cam
}

fn extract_crops(raw: &rawler::RawImage) -> [usize; 4] {
    let Some(rect) = raw.active_area.or(raw.crop_area) else {
        return [0, 0, 0, 0];
    };
    let top = rect.p.y;
    let left = rect.p.x;
    let right = raw.width.saturating_sub(rect.p.x.saturating_add(rect.d.w));
    let bottom = raw.height.saturating_sub(rect.p.y.saturating_add(rect.d.h));
    [top, right, bottom, left]
}

pub(super) fn convert(raw: rawler::RawImage, exif_orientation: Option<Orientation>) -> SensorImage {
    let cfa = extract_cfa(&raw);
    let blacklevels = extract_blacklevels(&raw, &cfa);
    let whitelevels = extract_whitelevels(&raw, &cfa);
    let xyz_to_cam = extract_xyz_to_cam(&raw);
    let crops = extract_crops(&raw);
    let orientation = match exif_orientation {
        Some(o) if o != Orientation::Unknown => o,
        _ => orientation(raw.orientation),
    };
    SensorImage {
        make: raw.clean_make,
        model: raw.clean_model,
        width: raw.width,
        height: raw.height,
        cpp: raw.cpp,
        wb_coeffs: raw.wb_coeffs,
        data: match raw.data {
            rawler::RawImageData::Integer(v) => SensorData::Integer(v),
            rawler::RawImageData::Float(v) => SensorData::Float(v),
        },
        blacklevels,
        whitelevels,
        xyz_to_cam,
        cfa,
        crops,
        orientation,
    }
}

fn decode_with_source(source: &RawSource, dummy: bool) -> Result<SensorImage, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let loader = rawler::global_loader();
        let params = RawDecodeParams::default();
        let decoder = loader.get_decoder(source).map_err(|e| e.to_string())?;
        let raw = decoder
            .raw_image(source, &params, dummy)
            .map_err(|e| e.to_string())?;
        let exif_orientation = decoder
            .raw_metadata(source, &params)
            .ok()
            .and_then(|meta| meta.exif.orientation)
            .map(|o| Orientation::from_tiff(u32::from(o)));
        Ok(convert(raw, exif_orientation))
    }))
    .unwrap_or_else(|_| Err("rawler panicked while decoding RAW file".to_string()))
}

pub(super) fn decode_bytes(path: &Path, bytes: Vec<u8>) -> Result<SensorImage, String> {
    let source = RawSource::new_from_shared_vec(Arc::new(bytes)).with_path(path);
    decode_with_source(&source, false)
}

pub(super) fn decode_metadata(bytes: Vec<u8>) -> Result<SensorImage, String> {
    let source = RawSource::new_from_shared_vec(Arc::new(bytes));
    decode_with_source(&source, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawler::decoders::Camera;
    use rawler::imgop::{Dim2, Point, Rect};
    use rawler::rawimage::{
        BlackLevel, CFAConfig, RawImage, RawImageData, RawPhotometricInterpretation, WhiteLevel,
    };
    use rawler::CFA;
    use std::collections::HashMap;

    fn sample_raw_image(cfa_name: &str) -> RawImage {
        let cfa = CFA::new(cfa_name);
        let mut cam = Camera::new();
        cam.make = "TestMake".to_string();
        cam.model = "TestModel".to_string();
        cam.clean_make = "TestMake".to_string();
        cam.clean_model = "TestModel".to_string();
        cam.cfa = cfa.clone();
        let mut color_matrix = HashMap::new();
        color_matrix.insert(
            Illuminant::D65,
            vec![0.7, -0.2, -0.1, -0.4, 1.2, 0.2, -0.05, 0.15, 0.8],
        );
        color_matrix.insert(Illuminant::A, vec![1.0; 9]);

        let photometric = RawPhotometricInterpretation::Cfa(CFAConfig::new_from_camera(&cam));
        RawImage {
            camera: cam.clone(),
            make: cam.make,
            model: cam.model,
            clean_make: cam.clean_make,
            clean_model: cam.clean_model,
            width: 100,
            height: 80,
            cpp: 1,
            bps: 14,
            wb_coeffs: [2.0, 1.0, 1.5, f32::NAN],
            whitelevel: WhiteLevel::new(vec![16383]),
            blacklevel: BlackLevel::new(&[512u16, 514, 516, 520], 2, 2, 1),
            xyz_to_cam: [[0.0; 3]; 4],
            photometric,
            active_area: Some(Rect::new(Point::new(4, 6), Dim2::new(90, 70))),
            crop_area: None,
            blackareas: Vec::new(),
            orientation: rawler::Orientation::Normal,
            data: RawImageData::Integer(vec![0; 100 * 80]),
            color_matrix,
            dng_tags: HashMap::new(),
            fuji_rotation_width: None,
        }
    }

    #[test]
    fn convert_maps_spatial_bayer_blacklevels_to_rgbe_and_prefers_d65_matrix() {
        // BGGR spatial order: (0,0)=B(512), (0,1)=G(514), (1,0)=G(516), (1,1)=R(520).
        let raw = sample_raw_image("BGGR");
        let sensor = convert(raw, Some(Orientation::Rotate90));

        assert_eq!(sensor.make, "TestMake");
        assert_eq!(sensor.model, "TestModel");
        assert_eq!(sensor.orientation, Orientation::Rotate90);
        // RGBE order: R=520, G=avg(514,516)=515, B=512, E=fallback(512).
        assert_eq!(sensor.blacklevels[0], 520);
        assert_eq!(sensor.blacklevels[1], 515);
        assert_eq!(sensor.blacklevels[2], 512);
        assert_eq!(sensor.whitelevels, [16383; 4]);
        // D65 matrix preferred over Illuminant::A.
        assert_eq!(sensor.xyz_to_cam[0], [0.7, -0.2, -0.1]);
        assert_eq!(sensor.xyz_to_cam[1], [-0.4, 1.2, 0.2]);
        assert_eq!(sensor.xyz_to_cam[2], [-0.05, 0.15, 0.8]);
        // active_area: x=4, y=6, w=90, h=70 on 100x80 -> [top=6, right=6, bottom=4, left=4].
        assert_eq!(sensor.crops, [6, 6, 4, 4]);
    }
}
