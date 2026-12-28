//! Checks for files that may be damaged or made to do harm: a file is only
//! read when it is an ordinary file of a sane length, a size written in a
//! header is compared with what the file can hold before anything is allocated
//! for it, and byte ranges from a file cannot overflow.

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

use image::{DynamicImage, ImageFormat, ImageReader, ImageResult};

/// Largest document or profile read whole into memory: project files,
/// templates, OCIO configurations and ICC profiles. Real ones stay far below.
pub const MAX_DOCUMENT_BYTES: u64 = 1 << 30;

/// Decoded samples (pixels times channels) any file may ask for: 1 GiB at the
/// four bytes per sample the JPEG 2000 and JPEG XL decoders use.
const FREE_SAMPLES: u64 = 1 << 28;
/// Above [`FREE_SAMPLES`] a file must hold a byte per this many samples. A
/// photograph needs hundreds of times more, so this only stops headers that
/// announce an image the file does not contain.
const MAX_SAMPLES_PER_BYTE: u64 = 8192;
/// No image is decoded above this many samples (2.8 gigapixels of RGB).
const MAX_SAMPLES: u64 = 1 << 33;

/// `len` bytes of `bytes` from `offset`, `None` when they are not all there.
/// Offsets and lengths read from a file can be any number.
pub fn slice_at(bytes: &[u8], offset: usize, len: usize) -> Option<&[u8]> {
    bytes.get(offset..offset.checked_add(len)?)
}

/// Opens an ordinary file. A pipe or a device never ends or never answers, so
/// reading one whole would hang or fill the memory. The check comes before the
/// open, because opening a pipe already waits for its writer.
pub fn open_regular_file(path: &Path) -> io::Result<File> {
    let not_a_file = || io::Error::new(io::ErrorKind::InvalidInput, "not a regular file");
    if !std::fs::metadata(path)?.is_file() {
        return Err(not_a_file());
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(not_a_file());
    }
    Ok(file)
}

/// Reads an ordinary file whole, whatever its size.
pub fn read_regular_file(path: &Path) -> io::Result<Vec<u8>> {
    read_regular_file_up_to(path, u64::MAX)
}

/// Reads an ordinary file whole; one longer than `max_bytes` is an error.
pub fn read_regular_file_up_to(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let file = open_regular_file(path)?;
    let too_large = |len: u64| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("the file is too large ({len} bytes, at most {max_bytes} are read)"),
        )
    };
    let len = file.metadata()?.len();
    if len > max_bytes {
        return Err(too_large(len));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    // The file may still grow while it is read.
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(too_large(bytes.len() as u64));
    }
    Ok(bytes)
}

/// Like `ImageReader::open`, for ordinary files only.
pub fn image_reader(path: &Path) -> ImageResult<ImageReader<BufReader<File>>> {
    let mut reader = ImageReader::new(BufReader::new(open_regular_file(path)?));
    if let Ok(format) = ImageFormat::from_path(path) {
        reader.set_format(format);
    }
    Ok(reader)
}

/// Like `image::open`, for ordinary files only.
pub fn open_image(path: &Path) -> ImageResult<DynamicImage> {
    image_reader(path)?.decode()
}

/// Checks the size a compressed image announces before it is decoded, and
/// returns its number of samples.
pub fn check_announced_size(
    width: u64,
    height: u64,
    channels: u64,
    file_bytes: usize,
) -> Result<u64, String> {
    let holds = (file_bytes as u64).saturating_mul(MAX_SAMPLES_PER_BYTE);
    let allowed = holds.clamp(FREE_SAMPLES, MAX_SAMPLES);
    width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(channels))
        .filter(|&samples| samples <= allowed)
        .ok_or_else(|| {
            format!(
                "the header announces {width}x{height} pixels with {channels} channels, \
                 too many for a file of {file_bytes} bytes"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_from_a_file_cannot_overflow() {
        let bytes = [1, 2, 3, 4];
        assert_eq!(slice_at(&bytes, 1, 2), Some(&bytes[1..3]));
        assert_eq!(slice_at(&bytes, 4, 0), Some(&bytes[4..]));
        assert_eq!(slice_at(&bytes, 3, 2), None);
        assert_eq!(slice_at(&bytes, usize::MAX, 2), None);
        assert_eq!(slice_at(&bytes, 2, usize::MAX), None);
    }

    #[test]
    fn announced_sizes_are_compared_with_the_file() {
        // Ordinary and very large photographs, at strong compression.
        assert!(check_announced_size(11_000, 9_000, 3, 5_000_000).is_ok());
        assert!(check_announced_size(60_000, 30_000, 3, 100_000_000).is_ok());
        // A blank small image compresses to almost nothing.
        assert!(check_announced_size(8_000, 6_000, 4, 200).is_ok());
        // A tiny file that announces a huge image, and sizes that overflow.
        assert!(check_announced_size(60_000, 30_000, 3, 1_000).is_err());
        assert!(check_announced_size(1 << 32, 1 << 32, 3, usize::MAX).is_err());
        assert!(check_announced_size(1 << 30, 1 << 30, 1, usize::MAX).is_err());
    }

    #[test]
    fn long_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long");
        std::fs::write(&path, [0; 11]).unwrap();
        assert_eq!(read_regular_file_up_to(&path, 11).unwrap().len(), 11);
        let err = read_regular_file_up_to(&path, 10).unwrap_err();
        assert!(err.to_string().contains("too large"), "{err}");
        assert!(read_regular_file(dir.path()).is_err());
    }

    /// A pipe without a writer blocks whoever opens it, so a missed check
    /// shows as a test that never ends.
    #[cfg(unix)]
    #[test]
    fn images_are_read_from_ordinary_files_and_links_only() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("a.png");
        image::RgbImage::new(3, 2).save(&png).unwrap();
        let link = dir.path().join("link.png");
        std::os::unix::fs::symlink(&png, &link).unwrap();
        for path in [&png, &link] {
            assert_eq!(open_image(path).unwrap().width(), 3);
            assert_eq!(
                image_reader(path).unwrap().into_dimensions().unwrap(),
                (3, 2)
            );
            assert_eq!(crate::input::load_image_dimensions(path).unwrap(), (3, 2));
        }
        for name in ["pipe.png", "pipe.dng", "pipe.insp"] {
            let pipe = dir.path().join(name);
            let made = std::process::Command::new("mkfifo").arg(&pipe).status();
            assert!(made.unwrap().success());
            assert!(open_image(&pipe).is_err());
            assert!(crate::input::load_image_dimensions(&pipe).is_err());
            assert!(crate::input::load_image(&pipe).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn devices_are_refused() {
        // Reading either of these to the end would never finish.
        for path in ["/dev/zero", "/dev/tty"] {
            if Path::new(path).exists() {
                let err = read_regular_file(Path::new(path)).unwrap_err();
                assert!(err.to_string().contains("not a regular file"), "{err}");
            }
        }
    }
}
