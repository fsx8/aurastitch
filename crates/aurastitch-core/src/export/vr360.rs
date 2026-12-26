use crate::three60::{extract_cube_face, CubeFace};
use image::DynamicImage;

pub fn validate_equirect_image_dimensions(width: u32, height: u32) -> Result<(), crate::Error> {
    if width == 0 || height == 0 {
        return Err(crate::Error::InvalidControlPoints {
            message: "invalid equirectangular image dimensions".to_string(),
        });
    }
    if width != height.saturating_mul(2) {
        return Err(crate::Error::InvalidControlPoints {
            message: format!("expected a 2:1 equirectangular panorama, got {width}x{height}"),
        });
    }
    Ok(())
}

pub fn equirect_to_cubemap_faces_rgba8(
    equirect: &DynamicImage,
    face_size: u32,
) -> Result<[(String, image::RgbaImage); 6], crate::Error> {
    if face_size == 0 {
        return Err(crate::Error::InvalidControlPoints {
            message: "invalid cubemap dimensions".to_string(),
        });
    }
    validate_equirect_image_dimensions(equirect.width(), equirect.height())?;

    let mut out: Vec<(String, image::RgbaImage)> = Vec::with_capacity(6);

    // px, nx, py, ny, pz, nz mapping
    let mapping = [
        ("px", CubeFace::Right),
        ("nx", CubeFace::Left),
        ("py", CubeFace::Up),
        ("ny", CubeFace::Down),
        ("pz", CubeFace::Front),
        ("nz", CubeFace::Back),
    ];

    for (name, face) in mapping {
        let img = extract_cube_face(equirect, face, face_size);
        out.push((name.to_string(), img));
    }

    out.try_into()
        .map_err(|_| crate::Error::InvalidControlPoints {
            message: "failed to collect cubemap faces".to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubemap_orientation_places_front_center_at_lon0_lat0() {
        let w = 64u32;
        let h = 32u32;
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let r = (x * 255 / (w - 1)) as u8;
                let g = (y * 255 / (h - 1)) as u8;
                img.put_pixel(x, y, image::Rgba([r, g, 0, 255]));
            }
        }
        let eq = DynamicImage::ImageRgba8(img);
        let faces = equirect_to_cubemap_faces_rgba8(&eq, 17).unwrap();
        let pz = &faces.iter().find(|(n, _)| n == "pz").unwrap().1;
        let center = pz.get_pixel(8, 8).0;

        // Center of equirect: x=32, y=16. r=32*255/63=129, g=16*255/31=131
        assert!((center[0] as i32 - 129).abs() <= 5);
        assert!((center[1] as i32 - 131).abs() <= 5);
    }

    #[test]
    fn rejects_non_2_to_1_equirect_inputs() {
        let eq = DynamicImage::ImageRgba8(image::RgbaImage::new(32, 32));
        let err = equirect_to_cubemap_faces_rgba8(&eq, 16).unwrap_err();
        assert!(err.to_string().contains("2:1 equirectangular panorama"));
    }
}
