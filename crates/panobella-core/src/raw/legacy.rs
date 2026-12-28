//! Non-DNG RAW formats through `rawloader` (LGPL-2.1). DNG never comes here: it
//! decodes through `raw::dng`. This module is the only user of `rawloader`.

use std::path::Path;

use super::sensor::{Cfa, Orientation, SensorData, SensorImage};

fn orientation(o: rawloader::Orientation) -> Orientation {
    use rawloader::Orientation as R;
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

pub(super) fn convert(raw: rawloader::RawImage) -> SensorImage {
    let cfa = if raw.cfa.width == 0 {
        Cfa::none()
    } else {
        let colors: Vec<u8> = (0..raw.cfa.height)
            .flat_map(|r| (0..raw.cfa.width).map(move |c| (r, c)))
            .map(|(r, c)| raw.cfa.color_at(r, c) as u8)
            .collect();
        Cfa::from_pattern(raw.cfa.width, raw.cfa.height, &colors).unwrap_or_else(Cfa::none)
    };
    SensorImage {
        make: raw.clean_make,
        model: raw.clean_model,
        width: raw.width,
        height: raw.height,
        cpp: raw.cpp,
        wb_coeffs: raw.wb_coeffs,
        data: match raw.data {
            rawloader::RawImageData::Integer(v) => SensorData::Integer(v),
            rawloader::RawImageData::Float(v) => SensorData::Float(v),
        },
        blacklevels: raw.blacklevels,
        whitelevels: raw.whitelevels,
        xyz_to_cam: raw.xyz_to_cam,
        cfa,
        crops: raw.crops,
        orientation: orientation(raw.orientation),
    }
}

pub(super) fn decode_file(path: &Path) -> Result<SensorImage, String> {
    rawloader::decode_file(path)
        .map(convert)
        .map_err(|e| e.to_string())
}

pub(super) fn decode_metadata(bytes: Vec<u8>) -> Result<SensorImage, String> {
    rawloader::decode_dummy(&mut std::io::Cursor::new(bytes))
        .map(convert)
        .map_err(|e| e.to_string())
}
