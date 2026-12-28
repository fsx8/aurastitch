//! macOS ImageIO HEIF decoder. ImageIO resolves the source color profile and
//! CoreGraphics converts the primary image to 8-bit SDR sRGB.
//! Auxiliary HDR gain maps and additional frames are not imported.
use crate::Error;
use image::DynamicImage;
use std::{
    ffi::{c_char, c_void},
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr,
};

type Ref = *const c_void;
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataCreate(allocator: Ref, bytes: *const u8, length: isize) -> Ref;
    fn CFRelease(value: Ref);
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: Ref,
        bytes: *const u8,
        length: isize,
        is_directory: bool,
    ) -> Ref;
    fn CFStringGetCString(value: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> bool;
    fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
    fn CFNumberGetValue(number: Ref, kind: i32, value: *mut c_void) -> bool;
}
#[link(name = "ImageIO", kind = "framework")]
extern "C" {
    fn CGImageSourceCreateWithData(data: Ref, options: Ref) -> Ref;
    fn CGImageSourceCreateWithURL(url: Ref, options: Ref) -> Ref;
    fn CGImageSourceGetType(source: Ref) -> Ref;
    fn CGImageSourceGetPrimaryImageIndex(source: Ref) -> usize;
    fn CGImageSourceCreateImageAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
    fn CGImageSourceCopyPropertiesAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
    static kCGImagePropertyOrientation: Ref;
    static kCGImagePropertyPixelWidth: Ref;
    static kCGImagePropertyPixelHeight: Ref;
}
#[repr(C)]
struct Point {
    x: f64,
    y: f64,
}
#[repr(C)]
struct Size {
    width: f64,
    height: f64,
}
#[repr(C)]
struct Rect {
    origin: Point,
    size: Size,
}
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    static kCGColorSpaceSRGB: Ref;
    fn CGColorSpaceCreateWithName(name: Ref) -> Ref;
    fn CGImageGetWidth(image: Ref) -> usize;
    fn CGImageGetHeight(image: Ref) -> usize;
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits: usize,
        stride: usize,
        space: Ref,
        info: u32,
    ) -> Ref;
    fn CGContextDrawImage(context: Ref, rect: Rect, image: Ref);
}
struct Owned(Ref);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}
fn owned(value: Ref, path: &Path, what: &str) -> Result<Owned, Error> {
    if value.is_null() {
        Err(super::decode_error_with_message(
            path,
            format!("HEIF ImageIO: {what}"),
        ))
    } else {
        Ok(Owned(value))
    }
}

// Check ImageIO's detected container type instead of trusting the extension.
unsafe fn validate_type(source: Ref, path: &Path) -> Result<(), Error> {
    let value = CGImageSourceGetType(source);
    let mut buffer = [0i8; 128];
    if value.is_null()
        || !CFStringGetCString(
            value,
            buffer.as_mut_ptr(),
            buffer.len() as isize,
            0x08000100,
        )
    {
        return Err(super::decode_error_with_message(
            path,
            "HEIF ImageIO: unknown container type".into(),
        ));
    }
    let kind = std::ffi::CStr::from_ptr(buffer.as_ptr()).to_bytes();
    if !matches!(
        kind,
        b"public.heic" | b"public.heif" | b"public.heics" | b"public.heifs"
    ) {
        return Err(super::decode_error_with_message(
            path,
            "HEIF ImageIO: file is not HEIC/HEIF".into(),
        ));
    }
    Ok(())
}

unsafe fn property_number(props: Ref, key: Ref) -> Option<i32> {
    let number = CFDictionaryGetValue(props, key);
    let mut value = 0i32;
    (!number.is_null() && CFNumberGetValue(number, 3, (&mut value as *mut i32).cast()))
        .then_some(value)
}

pub(super) fn dimensions(path: &Path) -> Result<(u32, u32), Error> {
    let bytes = path.as_os_str().as_bytes();
    let length = isize::try_from(bytes.len())
        .map_err(|_| super::decode_error_with_message(path, "HEIF path is too long".into()))?;
    unsafe {
        let url = owned(
            CFURLCreateFromFileSystemRepresentation(ptr::null(), bytes.as_ptr(), length, false),
            path,
            "invalid file path",
        )?;
        let source = owned(
            CGImageSourceCreateWithURL(url.0, ptr::null()),
            path,
            "invalid or unreadable image",
        )?;
        validate_type(source.0, path)?;
        let index = CGImageSourceGetPrimaryImageIndex(source.0);
        let props = owned(
            CGImageSourceCopyPropertiesAtIndex(source.0, index, ptr::null()),
            path,
            "cannot read image properties",
        )?;
        let width = property_number(props.0, kCGImagePropertyPixelWidth)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0);
        let height = property_number(props.0, kCGImagePropertyPixelHeight)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0);
        let (mut width, mut height) = width.zip(height).ok_or_else(|| {
            super::decode_error_with_message(path, "HEIF ImageIO: invalid dimensions".into())
        })?;
        if matches!(
            property_number(props.0, kCGImagePropertyOrientation),
            Some(5..=8)
        ) {
            std::mem::swap(&mut width, &mut height);
        }
        Ok((width, height))
    }
}

pub(super) fn decode(path: &Path, bytes: &[u8]) -> Result<DynamicImage, Error> {
    let length = isize::try_from(bytes.len())
        .map_err(|_| super::decode_error_with_message(path, "HEIF file is too large".into()))?;
    // Every Create/Copy object is released by Owned, and the bitmap context
    // is dropped before its backing Vec can move or be used again.
    unsafe {
        let data = owned(
            CFDataCreate(ptr::null(), bytes.as_ptr(), length),
            path,
            "cannot allocate input",
        )?;
        let source = owned(
            CGImageSourceCreateWithData(data.0, ptr::null()),
            path,
            "invalid or unsupported image",
        )?;
        validate_type(source.0, path)?;
        let index = CGImageSourceGetPrimaryImageIndex(source.0);
        let image = owned(
            CGImageSourceCreateImageAtIndex(source.0, index, ptr::null()),
            path,
            "cannot decode primary image",
        )?;
        let width = CGImageGetWidth(image.0);
        let height = CGImageGetHeight(image.0);
        let stride = width.checked_mul(4).ok_or_else(|| {
            super::decode_error_with_message(path, "HEIF dimensions overflow".into())
        })?;
        let len = stride.checked_mul(height).ok_or_else(|| {
            super::decode_error_with_message(path, "HEIF dimensions overflow".into())
        })?;
        image::Limits::default()
            .reserve(len as u64)
            .map_err(|source| Error::DecodeImage {
                path: path.to_path_buf(),
                source,
            })?;
        let (w, h) = (u32::try_from(width), u32::try_from(height));
        let (w, h) = (
            w.map_err(|_| {
                super::decode_error_with_message(path, "HEIF width exceeds limit".into())
            })?,
            h.map_err(|_| {
                super::decode_error_with_message(path, "HEIF height exceeds limit".into())
            })?,
        );
        let mut pixels = vec![0u8; len];
        let space = owned(
            CGColorSpaceCreateWithName(kCGColorSpaceSRGB),
            path,
            "cannot create sRGB color space",
        )?;
        let context = owned(
            CGBitmapContextCreate(
                pixels.as_mut_ptr().cast(),
                width,
                height,
                8,
                stride,
                space.0,
                (4 << 12) | 1,
            ),
            path,
            "cannot create bitmap",
        )?;
        CGContextDrawImage(
            context.0,
            Rect {
                origin: Point { x: 0.0, y: 0.0 },
                size: Size {
                    width: width as f64,
                    height: height as f64,
                },
            },
            image.0,
        );
        drop(context);
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let alpha = pixel[3] as u32;
            if alpha > 0 && alpha < 255 {
                for channel in &mut pixel[..3] {
                    *channel = ((*channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
        let mut result =
            DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, pixels).ok_or_else(
                || super::decode_error_with_message(path, "invalid HEIF bitmap".into()),
            )?);
        let props = CGImageSourceCopyPropertiesAtIndex(source.0, index, ptr::null());
        if !props.is_null() {
            let props = Owned(props);
            let number = CFDictionaryGetValue(props.0, kCGImagePropertyOrientation);
            let mut orientation = 1i32;
            if !number.is_null()
                && CFNumberGetValue(number, 3, (&mut orientation as *mut i32).cast())
            {
                if let Some(transform) = image::metadata::Orientation::from_exif(orientation as u8)
                {
                    result.apply_orientation(transform);
                }
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use image::GenericImageView;

    #[test]
    fn oriented_display_p3_heif_decodes_for_all_input_paths() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/oriented-display-p3.heic");
        let decoded = super::super::load_image(&path).unwrap();
        assert_eq!(decoded.dimensions(), (16, 32));
        assert_eq!(
            super::super::load_image_dimensions(&path).unwrap(),
            (16, 32)
        );
        assert_eq!(
            super::super::load_display_image(&path)
                .unwrap()
                .dimensions(),
            (16, 32)
        );
        let metadata = super::super::summarize_input_metadata(&path)
            .unwrap()
            .0
            .unwrap();
        assert_eq!(metadata.make_name.as_deref(), Some("Aura Fixture"));
        assert_eq!(metadata.orientation, Some(6));
        assert!((metadata.focal_length_mm.unwrap() - 5.4).abs() < 0.01);
        let top = decoded.get_pixel(8, 5).0;
        let bottom = decoded.get_pixel(8, 26).0;
        assert!(top[0] > 200 && top[1] < 60, "top: {top:?}");
        assert!(bottom[1] > 180 && bottom[0] < 60, "bottom: {bottom:?}");
        assert_eq!(top[3], 255);
        // ImageIO converts Display P3 red to sRGB, which clips the red and green
        // channels. Passing P3 component values through would leave red < 250.
        assert!(top[0] >= 250, "Display P3 red was not converted: {top:?}");
    }
    #[test]
    fn heif_extension_does_not_accept_a_png_container() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("not-heif.heic");
        image::RgbImage::new(2, 2)
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();
        assert!(super::super::load_image_dimensions(&path).is_err());
        assert!(super::super::load_image(&path).is_err());
    }
}
