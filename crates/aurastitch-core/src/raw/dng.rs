//! DNG sensor decoder (replaces the LGPL `rawloader` DNG path).
//!
//! Selection and metadata follow the decode AuraStitch has always used, so
//! existing renders do not move (checked byte-for-byte on every DNG in the
//! corpus and the test datasets):
//!
//! - the raw directory is the first, depth-first, whose `Compression` is 1
//!   (uncompressed), 7 (lossless JPEG) or 34892 (lossy JPEG, reported as
//!   unsupported) and whose `NewSubFileType` does not mark a reduced image;
//! - `BlackLevel`: one value for every colour, or the first four (the
//!   repeat-pattern and per-row/column delta tags are not applied);
//!   `WhiteLevel`: the first value; both limited to `u16`;
//! - white balance: `1 / AsShotNeutral`; colour matrix: `ColorMatrix2`, else
//!   `ColorMatrix1`, else sRGB (the illuminant-aware profile in
//!   `raw::dng_profile` takes precedence when it applies);
//! - crops from `ActiveArea`; orientation from the first `Orientation`.
//!
//! Sample decoding follows the TIFF/DNG specifications where the old decoder
//! did not, on layouts no corpus file uses: uncompressed samples honour the
//! file's byte order, packed depths other than 8/16 unpack MSB-first with
//! byte-aligned rows, every strip is read at its own offset, the
//! linearization table applies at every depth without dithering, and
//! lossless JPEG supports every predictor, 1–4 components, multiple strips,
//! tiles and restart intervals.

use super::ljpeg;
use super::sensor::{Cfa, Orientation, SensorData, SensorImage, SRGB_TO_XYZ};
use super::tiff_ifd::{tag, Entry, Ifd, Tiff};

/// Largest image side and pixel count accepted. Both come from the file, so
/// they are checked before anything is allocated.
const MAX_SIDE: usize = 65_535;
const MAX_PIXELS: usize = 500_000_000;

/// Whether `buf` is a TIFF carrying `DNGVersion`.
pub(crate) fn is_dng(buf: &[u8]) -> bool {
    Tiff::parse(buf).is_ok_and(|t| t.find(tag::DNG_VERSION).is_some())
}

fn need<'a>(ifd: &'a Ifd, t: u16, name: &str) -> Result<&'a Entry, String> {
    ifd.find(t).ok_or_else(|| format!("DNG: missing {name}"))
}

fn need_u32(buf: &[u8], ifd: &Ifd, t: u16, name: &str) -> Result<u32, String> {
    need(ifd, t, name)?
        .u32(buf, 0)
        .ok_or_else(|| format!("DNG: unreadable {name}"))
}

/// The full-resolution raw directory.
fn raw_directory<'a>(buf: &[u8], tiff: &'a Tiff) -> Result<&'a Ifd, String> {
    tiff.directories()
        .into_iter()
        .find(|ifd| {
            let Some(compression) = ifd.own(tag::COMPRESSION).and_then(|e| e.u32(buf, 0)) else {
                return false;
            };
            let reduced = ifd
                .find(tag::NEW_SUBFILE_TYPE)
                .and_then(|e| e.u32(buf, 0))
                .is_some_and(|v| v & 1 != 0);
            !reduced && matches!(compression, 1 | 7 | 34892)
        })
        .ok_or_else(|| "DNG: no full-resolution raw image".to_string())
}

/// Decodes a DNG. `dummy` reads the metadata only (empty sample data).
pub(crate) fn decode(buf: &[u8], dummy: bool) -> Result<SensorImage, String> {
    let tiff = Tiff::parse(buf)?;
    if tiff.find(tag::DNG_VERSION).is_none() {
        return Err("not a DNG (no DNGVersion)".into());
    }
    let raw = raw_directory(buf, &tiff)?;
    let width = need_u32(buf, raw, tag::IMAGE_WIDTH, "ImageWidth")? as usize;
    let height = need_u32(buf, raw, tag::IMAGE_LENGTH, "ImageLength")? as usize;
    let cpp = need_u32(buf, raw, tag::SAMPLES_PER_PIXEL, "SamplesPerPixel")? as usize;
    let linear = need_u32(buf, raw, tag::PHOTOMETRIC, "PhotometricInterpretation")? == 34892;
    if width == 0 || height == 0 || !(1..=4).contains(&cpp) {
        return Err(format!(
            "DNG: unsupported raw layout {width}x{height}x{cpp}"
        ));
    }
    if width > MAX_SIDE || height > MAX_SIDE || width * height > MAX_PIXELS {
        return Err(format!("DNG: {width}x{height} is too large"));
    }
    let data = if dummy {
        Vec::new()
    } else {
        let mut data = match need_u32(buf, raw, tag::COMPRESSION, "Compression")? {
            1 => decode_uncompressed(buf, raw, width * cpp, height)?,
            7 => decode_lossless(buf, raw, width * cpp, height, cpp)?,
            c => return Err(format!("DNG: compression {c} is not supported")),
        };
        linearize(buf, &tiff, &mut data);
        data
    };

    let make = tiff
        .find(tag::MAKE)
        .and_then(|e| e.str(buf))
        .unwrap_or("")
        .to_string();
    let model = tiff
        .find(tag::MODEL)
        .and_then(|e| e.str(buf))
        .unwrap_or("")
        .to_string();
    let orientation = tiff
        .find(tag::ORIENTATION)
        .and_then(|e| e.u32(buf, 0))
        .map_or(Orientation::Unknown, |v| Orientation::from_tiff(v & 0xffff));

    let wb_coeffs = match tiff.find(tag::AS_SHOT_NEUTRAL) {
        Some(e) => {
            let inv = |i| e.f32(buf, i).map_or(f32::NAN, |v| 1.0 / v);
            [inv(0), inv(1), inv(2), f32::NAN]
        }
        None => [f32::NAN; 4],
    };

    let blacklevels = match raw.find(tag::BLACK_LEVEL) {
        Some(e) if e.count() < 4 => [e.f32(buf, 0).unwrap_or(0.0) as u16; 4],
        Some(e) => std::array::from_fn(|i| e.f32(buf, i).unwrap_or(0.0) as u16),
        None => [0; 4],
    };
    let white = need_u32(buf, raw, tag::WHITE_LEVEL, "WhiteLevel")?.min(65_535) as u16;

    let xyz_to_cam = color_matrix(buf, &tiff)?;
    let cfa = if linear { Cfa::none() } else { cfa(buf, raw)? };
    let crops = match raw.find(tag::ACTIVE_AREA) {
        Some(e) => {
            let v = |i| e.u32(buf, i).unwrap_or(0) as usize;
            let (top, left, bottom, right) = (v(0), v(1), v(2), v(3));
            if bottom > height || right > width || top >= bottom || left >= right {
                return Err("DNG: ActiveArea outside the image".into());
            }
            [top, width - right, height - bottom, left]
        }
        None => [0; 4],
    };

    Ok(SensorImage {
        make,
        model,
        width,
        height,
        cpp,
        wb_coeffs,
        data: SensorData::Integer(data),
        blacklevels,
        whitelevels: [white; 4],
        xyz_to_cam,
        cfa,
        crops,
        orientation,
    })
}

fn color_matrix(buf: &[u8], tiff: &Tiff) -> Result<[[f32; 3]; 4], String> {
    let Some(m) = tiff
        .find(tag::COLOR_MATRIX_2)
        .or_else(|| tiff.find(tag::COLOR_MATRIX_1))
    else {
        let mut out = [[0.0; 3]; 4];
        out[..3].copy_from_slice(&SRGB_TO_XYZ);
        return Ok(out);
    };
    if m.count() > 12 {
        return Err(format!("DNG: colour matrix with {} entries", m.count()));
    }
    let mut out = [[0.0f32; 3]; 4];
    for i in 0..m.count() {
        out[i / 3][i % 3] = m.f32(buf, i).ok_or("DNG: unreadable colour matrix")?;
    }
    Ok(out)
}

fn cfa(buf: &[u8], raw: &Ifd) -> Result<Cfa, String> {
    let pattern = need(raw, tag::CFA_PATTERN, "CFAPattern")?;
    let colors = pattern
        .bytes(buf)
        .ok_or("DNG: unreadable CFAPattern")?
        .to_vec();
    let (rows, cols) = match raw.find(tag::CFA_REPEAT_PATTERN_DIM) {
        Some(d) => (
            d.u32(buf, 0).unwrap_or(0) as usize,
            d.u32(buf, 1).unwrap_or(0) as usize,
        ),
        None => match colors.len() {
            4 => (2, 2),
            16 => (8, 2),
            36 => (6, 6),
            144 => (12, 12),
            n => return Err(format!("DNG: CFA pattern of {n} entries")),
        },
    };
    Cfa::from_pattern(cols, rows, &colors).ok_or_else(|| "DNG: unsupported CFA pattern".to_string())
}

/// Strip byte ranges of `raw`, in order.
fn strips(buf: &[u8], raw: &Ifd) -> Result<Vec<(usize, usize)>, String> {
    let offsets = need(raw, tag::STRIP_OFFSETS, "StripOffsets")?;
    let counts = raw.find(tag::STRIP_BYTE_COUNTS);
    (0..offsets.count())
        .map(|i| {
            let start = offsets.u32(buf, i).ok_or("DNG: unreadable StripOffsets")? as usize;
            let len = match counts.and_then(|c| c.u32(buf, i)) {
                Some(n) => n as usize,
                // A missing count: everything to the end of the file.
                None => buf.len().saturating_sub(start),
            };
            if start > buf.len() {
                return Err("DNG: strip outside the file".to_string());
            }
            Ok((start, (start + len).min(buf.len())))
        })
        .collect()
}

fn decode_uncompressed(
    buf: &[u8],
    raw: &Ifd,
    row_samples: usize,
    height: usize,
) -> Result<Vec<u16>, String> {
    let bps = need_u32(buf, raw, tag::BITS_PER_SAMPLE, "BitsPerSample")?;
    if !(1..=16).contains(&bps) {
        return Err(format!("DNG: {bps} bits per sample"));
    }
    let little = buf.starts_with(b"II");
    let row_bytes = (row_samples * bps as usize).div_ceil(8);
    let rows_per_strip = raw
        .find(tag::ROWS_PER_STRIP)
        .and_then(|e| e.u32(buf, 0))
        .map_or(height, |v| (v as usize).clamp(1, height));
    let strips = strips(buf, raw)?;
    if row_bytes * height > buf.len() {
        return Err("DNG: truncated raw strip".into());
    }
    let mut out = vec![0u16; row_samples * height];
    use rayon::prelude::*;
    out.par_chunks_mut(row_samples * rows_per_strip)
        .enumerate()
        .try_for_each(|(s, rows)| -> Result<(), String> {
            let &(start, end) = strips
                .get(s)
                .or_else(|| (strips.len() == 1).then(|| &strips[0]))
                .ok_or("DNG: fewer strips than rows")?;
            // A single strip covers every row; otherwise one strip per band.
            let first_row = if strips.len() == 1 {
                s * rows_per_strip
            } else {
                0
            };
            for (r, row) in rows.chunks_mut(row_samples).enumerate() {
                let at = start + (first_row + r) * row_bytes;
                let src = buf
                    .get(at..at + row_bytes)
                    .filter(|_| at + row_bytes <= end)
                    .ok_or("DNG: truncated raw strip")?;
                unpack_row(src, row, bps, little);
            }
            Ok(())
        })?;
    Ok(out)
}

/// Maps stored values through the `LinearizationTable`, if there is one,
/// whatever the compression; values past its end take its last entry.
fn linearize(buf: &[u8], tiff: &Tiff, data: &mut [u16]) {
    use rayon::prelude::*;
    let Some(table) = tiff.find(tag::LINEARIZATION_TABLE) else {
        return;
    };
    let lut: Vec<u16> = (0..table.count().min(65_536))
        .map(|i| table.u32(buf, i).unwrap_or(0) as u16)
        .collect();
    if let Some(&last) = lut.last() {
        data.par_iter_mut()
            .for_each(|v| *v = lut.get(usize::from(*v)).copied().unwrap_or(last));
    }
}

fn unpack_row(src: &[u8], row: &mut [u16], bps: u32, little: bool) {
    match bps {
        16 => {
            for (o, b) in row.iter_mut().zip(src.as_chunks::<2>().0) {
                *o = if little {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                };
            }
        }
        8 => {
            for (o, &b) in row.iter_mut().zip(src) {
                *o = u16::from(b);
            }
        }
        _ => {
            // MSB-first bit packing (TIFF FillOrder 1).
            let mut acc = 0u32;
            let mut n = 0u32;
            let mut bytes = src.iter();
            for o in row.iter_mut() {
                while n < bps {
                    acc = (acc << 8) | u32::from(*bytes.next().unwrap_or(&0));
                    n += 8;
                }
                n -= bps;
                *o = ((acc >> n) & ((1 << bps) - 1)) as u16;
            }
        }
    }
}

fn decode_lossless(
    buf: &[u8],
    raw: &Ifd,
    row_samples: usize,
    height: usize,
    cpp: usize,
) -> Result<Vec<u16>, String> {
    use rayon::prelude::*;
    // Every sample takes at least one bit in a lossless JPEG scan.
    if (row_samples * height).div_ceil(8) > buf.len() {
        return Err(format!(
            "DNG: {} bytes cannot hold {row_samples}x{height} samples",
            buf.len()
        ));
    }
    let mut out = vec![0u16; row_samples * height];
    // Own tag only: a strip-based raw may have a tiled preview in a child.
    if let Some(offsets) = raw.own(tag::TILE_OFFSETS) {
        let tile_w = need_u32(buf, raw, tag::TILE_WIDTH, "TileWidth")? as usize * cpp;
        let tile_h = need_u32(buf, raw, tag::TILE_LENGTH, "TileLength")? as usize;
        if tile_w == 0 || tile_h == 0 {
            return Err("DNG: empty tiles".into());
        }
        let cols = row_samples.div_ceil(tile_w);
        let rows = height.div_ceil(tile_h);
        if cols * rows != offsets.count() {
            return Err(format!(
                "DNG: {} tiles for {} offsets",
                cols * rows,
                offsets.count()
            ));
        }
        let counts = raw.find(tag::TILE_BYTE_COUNTS);
        out.par_chunks_mut(row_samples * tile_h.min(height))
            .enumerate()
            .try_for_each(|(tr, band)| -> Result<(), String> {
                let band_h = band.len() / row_samples;
                for tc in 0..cols {
                    let i = tr * cols + tc;
                    let start = offsets.u32(buf, i).ok_or("DNG: unreadable TileOffsets")? as usize;
                    let end = counts
                        .and_then(|c| c.u32(buf, i))
                        .map_or(buf.len(), |n| (start + n as usize).min(buf.len()));
                    let src = buf.get(start..end).ok_or("DNG: tile outside the file")?;
                    let x0 = tc * tile_w;
                    let w = (row_samples - x0).min(tile_w);
                    ljpeg::decode_into(src, band, x0, row_samples, w, band_h, (tile_w, tile_h))?;
                }
                Ok(())
            })?;
        return Ok(out);
    }
    let strips = strips(buf, raw)?;
    let rows_per_strip = if strips.len() == 1 {
        height
    } else {
        need_u32(buf, raw, tag::ROWS_PER_STRIP, "RowsPerStrip")? as usize
    };
    if rows_per_strip == 0 || height.div_ceil(rows_per_strip) > strips.len() {
        return Err("DNG: fewer strips than rows".into());
    }
    let rows_per_strip = rows_per_strip.min(height);
    out.par_chunks_mut(row_samples * rows_per_strip)
        .zip(strips.par_iter())
        .try_for_each(|(band, &(start, end))| {
            let band_h = band.len() / row_samples;
            let strip = buf.get(start..end).ok_or("DNG: strip outside the file")?;
            let full = (row_samples, rows_per_strip);
            ljpeg::decode_into(strip, band, 0, row_samples, row_samples, band_h, full)
        })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little-endian DNG with one directory: a 2x2 RGGB raw plus `extra`
    /// entries (`tag, type, values`), and `payload` appended; an entry value
    /// of `u32::MAX` stands for the payload's offset.
    fn dng(width: u32, height: u32, extra: &[(u16, u16, Vec<u32>)], payload: &[u8]) -> Vec<u8> {
        let mut entries = vec![
            (tag::IMAGE_WIDTH, 4, vec![width]),
            (tag::IMAGE_LENGTH, 4, vec![height]),
            (tag::BITS_PER_SAMPLE, 3, vec![16]),
            (tag::PHOTOMETRIC, 3, vec![32803]),
            (tag::SAMPLES_PER_PIXEL, 3, vec![1]),
            (tag::CFA_REPEAT_PATTERN_DIM, 3, vec![2, 2]),
            (tag::CFA_PATTERN, 1, vec![0, 1, 1, 2]),
            (tag::DNG_VERSION, 1, vec![1, 4, 0, 0]),
            (tag::WHITE_LEVEL, 4, vec![4095]),
        ];
        entries.extend_from_slice(extra);
        entries.sort_by_key(|e| e.0);
        let values = |v: &[u32], typ: u16, at: u32| -> Vec<u8> {
            v.iter()
                .map(|&x| if x == u32::MAX { at } else { x })
                .flat_map(|x| x.to_le_bytes()[..type_size(typ)].to_vec())
                .collect()
        };
        let data_at = 8 + 2 + 12 * entries.len() + 4;
        let spill: usize = entries
            .iter()
            .map(|(_, t, v)| v.len() * type_size(*t))
            .filter(|&n| n > 4)
            .sum();
        let payload_at = (data_at + spill) as u32;
        let mut b = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
        b.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        let mut data = Vec::new();
        for (t, typ, v) in &entries {
            b.extend_from_slice(&t.to_le_bytes());
            b.extend_from_slice(&typ.to_le_bytes());
            b.extend_from_slice(&(v.len() as u32).to_le_bytes());
            let mut raw = values(v, *typ, payload_at);
            if raw.len() > 4 {
                b.extend_from_slice(&((data_at + data.len()) as u32).to_le_bytes());
                data.extend_from_slice(&raw);
            } else {
                raw.resize(4, 0);
                b.extend_from_slice(&raw);
            }
        }
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&data);
        b.extend_from_slice(payload);
        b
    }

    fn type_size(typ: u16) -> usize {
        match typ {
            1 => 1,
            3 => 2,
            _ => 4,
        }
    }

    fn samples(image: SensorImage) -> Vec<u16> {
        match image.data {
            SensorData::Integer(v) => v,
            _ => panic!("integer data expected"),
        }
    }

    #[test]
    fn the_linearization_table_applies_to_lossless_jpeg_too() {
        let stored: Vec<u16> = (0..16).collect();
        let jpeg = ljpeg::tests::encode(&stored, 4, 4, 1, 12, 1, 0);
        let lut: Vec<u32> = (0..12).map(|i| i * 100).collect();
        let file = dng(
            4,
            4,
            &[
                (tag::COMPRESSION, 3, vec![7]),
                (tag::STRIP_OFFSETS, 4, vec![u32::MAX]),
                (tag::LINEARIZATION_TABLE, 3, lut),
            ],
            &jpeg,
        );
        let got = samples(decode(&file, false).unwrap());
        let want: Vec<u16> = (0..16).map(|i| i.min(11) * 100).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn hostile_sizes_are_errors_not_allocations() {
        let strip = (tag::STRIP_OFFSETS, 4, vec![u32::MAX]);
        for compression in [1, 7] {
            let c = (tag::COMPRESSION, 3, vec![compression]);
            for (w, h) in [(u32::MAX, u32::MAX), (1, u32::MAX), (60_000, 60_000)] {
                assert!(decode(&dng(w, h, &[c.clone(), strip.clone()], &[0; 64]), false).is_err());
            }
        }
        // Tiles far larger than the image must not overflow the band size.
        let tiled = |tw: u32, th: u32| {
            [
                (tag::COMPRESSION, 3, vec![7]),
                (tag::TILE_WIDTH, 4, vec![tw]),
                (tag::TILE_LENGTH, 4, vec![th]),
                (tag::TILE_OFFSETS, 4, vec![u32::MAX]),
            ]
        };
        assert!(decode(&dng(4, 4, &tiled(u32::MAX, u32::MAX), &[0; 64]), false).is_err());
        assert!(decode(&dng(4, 4, &tiled(0, 4), &[0; 64]), false).is_err());
        // An inverted active area.
        let area = [
            (tag::COMPRESSION, 3, vec![1]),
            strip,
            (tag::ACTIVE_AREA, 4, vec![3, 0, 1, 4]),
        ];
        assert!(decode(&dng(4, 4, &area, &[0; 64]), false).is_err());
    }

    #[test]
    fn sizes_the_file_cannot_hold_are_refused_up_front() {
        // 400 megapixels, within the limits, in a file of a few hundred bytes.
        for (compression, message) in [(1, "truncated"), (7, "cannot hold")] {
            let tags = [
                (tag::COMPRESSION, 3, vec![compression]),
                (tag::STRIP_OFFSETS, 4, vec![u32::MAX]),
            ];
            let err = decode(&dng(20_000, 20_000, &tags, &[0; 64]), false).unwrap_err();
            assert!(err.contains(message), "{err}");
        }
    }

    #[test]
    fn unpacks_msb_first_depths() {
        // 12-bit: 0xABC, 0x123 -> AB C1 23.
        let mut row = [0u16; 2];
        unpack_row(&[0xAB, 0xC1, 0x23], &mut row, 12, true);
        assert_eq!(row, [0xABC, 0x123]);
        // 10-bit: 0x3FF, 0x001, 0x155, 0x2AA -> FF C0 15 56 AA.
        let mut row = [0u16; 4];
        unpack_row(&[0xFF, 0xC0, 0x15, 0x56, 0xAA], &mut row, 10, true);
        assert_eq!(row, [0x3FF, 0x001, 0x155, 0x2AA]);
        let mut row = [0u16; 1];
        unpack_row(&[0x12, 0x34], &mut row, 16, false);
        assert_eq!(row, [0x1234]);
    }
}
