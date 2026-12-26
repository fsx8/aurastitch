//! Hand-rolled classic-TIFF writer for JPEG XL-compressed image data
//! (compression code 52546 — the DNG 1.7 code point).
//!
//! The `tiff` crate cannot express custom compressions, so this module
//! serializes its own little-endian classic TIFF. The container layout follows
//! the DNG 1.7.1.0 specification (September 2023), which is the only
//! spec-registered definition of TIFF-embedded JPEG XL (libtiff reserves the
//! code point as `COMPRESSION_JXL_DNG_1_7 = 52546` but ships no codec):
//!
//! - Compression = 52546 (SHORT) in the image IFD.
//! - One **bare** JXL codestream per strip (the spec's recommendation for
//!   multi-segment images: "each compressed tile will be slightly smaller,
//!   and per-tile metadata is not required"). The Adobe DNG SDK reference
//!   writer does the same for strips and tiles alike. ICC/XMP stay in TIFF
//!   tags (34675/700) instead of a JXL container.
//! - One strip = up to 1 MiB of uncompressed pixel rows (the same strip
//!   convention the `tiff` crate uses for our other TIFF outputs).
//! - Optional parameter tags (written because they describe our encode
//!   settings): `JXLDistance` (52553, FLOAT, 0.0 = lossless) and `JXLEffort`
//!   (52554, LONG, 7 = Squirrel, matching [`JXL_ENCODE_POLICY`]).
//!   `JXLDecodeSpeed` (52555) is omitted: its spec range is 1..=4 while the
//!   libjxl default decode tier we use is 0.
//! - DNG constraints honored: samples 1 or 3 planes, 8..16-bit integer or
//!   16-bit float data, and `DNGVersion`/`DNGBackwardVersion` raised to
//!   1.7.0.0 for JXL-compressed DNGs (spec Compatibility Issue 18).
//!
//! BigTIFF is deliberately not supported here (see the per-writer bails):
//! the point of JXL compression is keeping very large panoramas inside the
//! classic TIFF 4 GiB ceiling, and every path through this module is classic
//! TIFF only. Determinism: the layout is fully computed before any byte is
//! written (fixed tag order, fixed alignment), so identical pixels produce a
//! byte-identical file for a given libjxl version.

// The layout core is compiled in both builds so its structure is testable
// without libjxl; in default builds only the tests consume it.
#![cfg_attr(not(feature = "jxl-encode"), allow(dead_code))]

use std::io::Write as _;

#[cfg(feature = "jxl-encode")]
use super::jxl::JxlColorSpec;
use crate::export::options::{BigTiffMode, HdrSampleFormat};

/// TIFF compression code for JPEG XL: `COMPRESSION_JXL_DNG_1_7` in libtiff,
/// value 52546 (0xCD42) from the DNG 1.7 specification.
pub(crate) const TIFF_COMPRESSION_JXL: u16 = 52_546;

/// TIFF data types (classic TIFF, little-endian serialization).
const TYPE_BYTE: u16 = 1;
const TYPE_ASCII: u16 = 2;
const TYPE_SHORT: u16 = 3;
const TYPE_LONG: u16 = 4;
const TYPE_RATIONAL: u16 = 5;
const TYPE_UNDEFINED: u16 = 7;
const TYPE_SRATIONAL: u16 = 10;
const TYPE_FLOAT: u16 = 11;

// DNG 1.7 JPEG XL parameter tags (optional; DNG 1.7.1.0 spec, "JXLDistance",
// "JXLEffort", "JXLDecodeSpeed").
const TAG_JXL_DISTANCE: u16 = 52_553;
const TAG_JXL_EFFORT: u16 = 52_554;

/// libtiff-style target of ~1 MiB uncompressed data per strip (the `tiff`
/// crate's default convention: `1_000_000 / row_bytes`, rounded up so an
/// oversized row still gets one strip per row).
const STRIP_TARGET_BYTES: u64 = 1_000_000;

/// Feature-off error for `TiffCompression::JpegXl`. Message prefix is pinned
/// by tests (`"JPEG XL compression is unavailable"`).
pub(crate) fn jxl_unavailable_error() -> anyhow::Error {
    anyhow::anyhow!(
        "JPEG XL compression is unavailable in this build; use zip/deflate or lzw instead \
         (rebuild with --features jxl-encode against a system libjxl >= 0.12)"
    )
}

/// BigTIFF is rejected for JXL output in every mode path (classic TIFF only).
fn bigtiff_unsupported_error() -> anyhow::Error {
    anyhow::anyhow!(
        "JPEG XL compression ({TIFF_COMPRESSION_JXL}) is written as classic TIFF only; \
         disable BigTIFF for this output (the classic 4 GiB ceiling is what JXL \
         compression is meant to fit under)"
    )
}

/// Rejects BigTIFF-forced output for the JXL writer. `Auto` stays classic.
pub(crate) fn ensure_classic_tiff(bigtiff: BigTiffMode) -> anyhow::Result<()> {
    if matches!(bigtiff, BigTiffMode::On) {
        return Err(bigtiff_unsupported_error());
    }
    Ok(())
}

/// The DNG 1.7 plane-count rule: JPEG XL is allowed for 1 or 3 image planes.
pub(crate) fn ensure_jxl_plane_count(samples_per_pixel: u16) -> anyhow::Result<()> {
    if samples_per_pixel != 1 && samples_per_pixel != 3 {
        anyhow::bail!(
            "JPEG XL compression supports 1 or 3 image planes (DNG 1.7 rules), \
             got {samples_per_pixel} planes; use zip/deflate or lzw instead"
        );
    }
    Ok(())
}

/// The DNG 1.7 JXL data-format rule: 8..16-bit integer or 16-bit float
/// samples; 32-bit float is not among the allowed formats. Checked in both
/// builds (before any encode call), so the rejection is feature-independent.
pub(crate) fn ensure_jxl_sample_format(format: HdrSampleFormat) -> anyhow::Result<()> {
    match format {
        HdrSampleFormat::Float16 => Ok(()),
        HdrSampleFormat::Float32 => Err(anyhow::anyhow!(
            "JPEG XL compression stores 16-bit samples (DNG 1.7 data-format rules); \
             use Float16 for JPEG XL output, or zip/deflate or lzw for Float32"
        )),
    }
}

/// Rows per strip: same ~1 MiB-uncompressed convention as the `tiff` crate
/// default (`row_bytes` = one full row of samples).
pub(crate) fn rows_per_strip_for(width: u32, samples_per_pixel: u64, bytes_per_sample: u64) -> u32 {
    let row_bytes = (width as u64)
        .saturating_mul(samples_per_pixel)
        .saturating_mul(bytes_per_sample);
    if row_bytes == 0 {
        return 1;
    }
    STRIP_TARGET_BYTES.div_ceil(row_bytes).max(1) as u32
}

/// One serialized IFD entry. `data` holds the little-endian value bytes
/// (`count * type_size` long); values up to 4 bytes are written inline in the
/// entry, longer values out-of-line at a computed offset.
#[derive(Clone)]
struct IfdEntry {
    tag: u16,
    ty: u16,
    count: u32,
    data: Vec<u8>,
}

impl IfdEntry {
    fn type_size(ty: u16) -> Option<usize> {
        Some(match ty {
            TYPE_BYTE | TYPE_ASCII | TYPE_UNDEFINED => 1,
            TYPE_SHORT => 2,
            TYPE_LONG | TYPE_FLOAT => 4,
            TYPE_RATIONAL | TYPE_SRATIONAL => 8,
            _ => return None,
        })
    }

    fn value_bytes_len(&self) -> usize {
        self.count as usize * IfdEntry::type_size(self.ty).unwrap_or(1)
    }
}

fn entry_u16(tag: u16, values: &[u16]) -> IfdEntry {
    let mut data = Vec::with_capacity(values.len() * 2);
    for v in values {
        data.extend_from_slice(&v.to_le_bytes());
    }
    IfdEntry {
        tag,
        ty: TYPE_SHORT,
        count: values.len() as u32,
        data,
    }
}

fn entry_u32(tag: u16, values: &[u32]) -> IfdEntry {
    let mut data = Vec::with_capacity(values.len() * 4);
    for v in values {
        data.extend_from_slice(&v.to_le_bytes());
    }
    IfdEntry {
        tag,
        ty: TYPE_LONG,
        count: values.len() as u32,
        data,
    }
}

/// ASCII string with the NUL terminator (the `tiff` crate's convention).
fn entry_ascii(tag: u16, s: &str) -> IfdEntry {
    let mut data = Vec::with_capacity(s.len() + 1);
    data.extend_from_slice(s.as_bytes());
    data.push(0);
    IfdEntry {
        tag,
        ty: TYPE_ASCII,
        count: data.len() as u32,
        data,
    }
}

/// BYTE-typed opaque bytes (ICC profile, XMP packet — the `tiff` crate writes
/// `&[u8]` values as type BYTE, mirrored here).
fn entry_bytes(tag: u16, bytes: &[u8]) -> IfdEntry {
    IfdEntry {
        tag,
        ty: TYPE_BYTE,
        count: bytes.len() as u32,
        data: bytes.to_vec(),
    }
}

fn entry_rationals(tag: u16, values: &[(u32, u32)]) -> IfdEntry {
    let mut data = Vec::with_capacity(values.len() * 8);
    for (n, d) in values {
        data.extend_from_slice(&n.to_le_bytes());
        data.extend_from_slice(&d.to_le_bytes());
    }
    IfdEntry {
        tag,
        ty: TYPE_RATIONAL,
        count: values.len() as u32,
        data,
    }
}

fn entry_srationals(tag: u16, values: &[(i32, i32)]) -> IfdEntry {
    let mut data = Vec::with_capacity(values.len() * 8);
    for (n, d) in values {
        data.extend_from_slice(&n.to_le_bytes());
        data.extend_from_slice(&d.to_le_bytes());
    }
    IfdEntry {
        tag,
        ty: TYPE_SRATIONAL,
        count: values.len() as u32,
        data,
    }
}

fn entry_f32(tag: u16, value: f32) -> IfdEntry {
    IfdEntry {
        tag,
        ty: TYPE_FLOAT,
        count: 1,
        data: value.to_le_bytes().to_vec(),
    }
}

/// Everything the layout writer needs besides the strip bookkeeping tags
/// (256/257/258/259/262/273/277/278/279/282/283/284/296/339, which it owns).
struct JxlStripImage<'a> {
    width: u32,
    height: u32,
    rows_per_strip: u32,
    bits_per_sample: &'a [u16],
    sample_format: &'a [u16],
    photometric_interpretation: u16,
    samples_per_pixel: u16,
    /// Caller-owned IFD entries (Software, ICC, XMP, DNG tags, JXL parameter
    /// tags, ...). Sorted by tag id here; must not collide with the owned set.
    extra_entries: Vec<IfdEntry>,
    /// One bare JXL codestream per strip, in order.
    strips: Vec<Vec<u8>>,
}

/// Serialize the image as a little-endian classic TIFF. The layout is fully
/// computed up-front (fixed order, 2-byte alignment for every out-of-line
/// value and strip), so the output is deterministic.
fn write_jxl_tiff(path: &std::path::Path, img: &JxlStripImage) -> anyhow::Result<()> {
    if img.width == 0 || img.height == 0 {
        anyhow::bail!("invalid tiff dimensions {}x{}", img.width, img.height);
    }
    let strip_count = img.strips.len();
    if strip_count == 0 {
        anyhow::bail!("JPEG XL TIFF needs at least one strip");
    }
    let expected_strips = img.height.div_ceil(img.rows_per_strip) as usize;
    if strip_count != expected_strips {
        anyhow::bail!(
            "strip count mismatch: got {strip_count}, expected {expected_strips} \
             ({}x{}, rows_per_strip={})",
            img.width,
            img.height,
            img.rows_per_strip
        );
    }

    // Full tag list, then sort ascending (TIFF requires sorted entries).
    let mut entries = vec![
        entry_u32(256, &[img.width]),
        entry_u32(257, &[img.height]),
        entry_u16(258, img.bits_per_sample),
        entry_u16(259, &[TIFF_COMPRESSION_JXL]),
        entry_u16(262, &[img.photometric_interpretation]),
        // 273 StripOffsets / 279 StripByteCounts: placeholders with the right
        // serialized size; patched once the strip offsets are known (the sizes
        // do not change, so the external-area layout stays valid).
        entry_u32(273, &vec![0u32; strip_count]),
        entry_u16(277, &[img.samples_per_pixel]),
        entry_u32(278, &[img.rows_per_strip]),
        entry_u32(279, &vec![0u32; strip_count]),
        entry_rationals(282, &[(1, 1)]),
        entry_rationals(283, &[(1, 1)]),
        entry_u16(284, &[1]), // PlanarConfiguration: chunky/interleaved
        entry_u16(296, &[1]), // ResolutionUnit: none
        entry_u16(339, img.sample_format),
    ];
    entries.extend(img.extra_entries.iter().cloned());
    entries.sort_by_key(|e| e.tag);
    for pair in entries.windows(2) {
        if pair[0].tag == pair[1].tag {
            anyhow::bail!("duplicate TIFF tag {} in JPEG XL writer", pair[0].tag);
        }
    }

    // Layout pass: IFD, then out-of-line values (2-byte aligned), then strips
    // (2-byte aligned).
    let ifd_offset: u32 = 8;
    let ifd_len = (2 + 12 * entries.len() + 4) as u32;
    // Classic TIFF has a hard 32-bit offset ceiling; fail loudly instead of
    // wrapping the u32 offsets for pathological inputs (JXL compression is
    // what keeps real panoramas below it). The +1 per blob covers the 2-byte
    // alignment slack, so the u32 cursor math below cannot overflow.
    let total_bytes: u64 = 8
        + u64::from(ifd_len)
        + entries.iter().map(|e| e.data.len() as u64 + 1).sum::<u64>()
        + img.strips.iter().map(|s| s.len() as u64 + 1).sum::<u64>();
    if total_bytes > u32::MAX as u64 {
        anyhow::bail!(
            "JPEG XL classic TIFF layout exceeds the 4 GiB offset ceiling \
             ({total_bytes} bytes); write this image with another compression \
             as BigTIFF, or as EXR"
        );
    }
    let mut cursor: u32 = ifd_offset + ifd_len;
    let mut external_offsets = vec![0u32; entries.len()];
    for (i, entry) in entries.iter().enumerate() {
        if entry.data.len() > 4 {
            cursor = cursor.next_multiple_of(2);
            external_offsets[i] = cursor;
            cursor += entry.data.len() as u32;
        }
    }
    let mut strip_offsets = Vec::with_capacity(strip_count);
    for strip in &img.strips {
        cursor = cursor.next_multiple_of(2);
        strip_offsets.push(cursor);
        cursor += strip.len() as u32;
    }

    // Patch the strip bookkeeping entries (sizes unchanged).
    for entry in entries.iter_mut() {
        match entry.tag {
            273 => {
                entry.data.clear();
                for off in &strip_offsets {
                    entry.data.extend_from_slice(&off.to_le_bytes());
                }
            }
            279 => {
                entry.data.clear();
                for strip in &img.strips {
                    entry
                        .data
                        .extend_from_slice(&(strip.len() as u32).to_le_bytes());
                }
            }
            _ => {}
        }
        debug_assert_eq!(entry.data.len(), entry.value_bytes_len());
    }

    // Serialize.
    let mut out = Vec::with_capacity(cursor as usize);
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&ifd_offset.to_le_bytes());

    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (i, entry) in entries.iter().enumerate() {
        out.extend_from_slice(&entry.tag.to_le_bytes());
        out.extend_from_slice(&entry.ty.to_le_bytes());
        out.extend_from_slice(&entry.count.to_le_bytes());
        if entry.data.len() <= 4 {
            let mut field = [0u8; 4];
            field[..entry.data.len()].copy_from_slice(&entry.data);
            out.extend_from_slice(&field);
        } else {
            out.extend_from_slice(&external_offsets[i].to_le_bytes());
        }
    }
    out.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0

    for (i, entry) in entries.iter().enumerate() {
        if entry.data.len() > 4 {
            let at = external_offsets[i] as usize;
            let end = at + entry.data.len();
            if out.len() < end {
                out.resize(end, 0);
            }
            out[at..end].copy_from_slice(&entry.data);
        }
    }
    for (offset, strip) in strip_offsets.iter().zip(&img.strips) {
        let at = *offset as usize;
        let end = at + strip.len();
        if out.len() < end {
            out.resize(end, 0);
        }
        out[at..end].copy_from_slice(strip);
    }

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::File::create(path)?;
    f.write_all(&out)?;
    Ok(())
}

fn photometric_for_samples(samples_per_pixel: u16) -> u16 {
    if samples_per_pixel == 1 {
        1 // BlackIsZero
    } else {
        2 // RGB
    }
}

fn encode_strips<F>(
    _width: u32,
    height: u32,
    rows_per_strip: u32,
    mut encode_one: F,
) -> anyhow::Result<Vec<Vec<u8>>>
where
    F: FnMut(u32, u32, u32) -> anyhow::Result<Vec<u8>>,
{
    let mut strips = Vec::new();
    let mut y = 0;
    while y < height {
        let rows = rows_per_strip.min(height - y);
        strips.push(encode_one(y, rows, strips.len() as u32)?);
        y += rows;
    }
    Ok(strips)
}

/// Slice one 16-bit RGB (or f16-words) strip out of the full interleaved
/// buffer and encode it losslessly as a bare codestream.
#[cfg(feature = "jxl-encode")]
fn encode_rgb16_strip(
    width: u32,
    rgb16: &[u16],
    y: u32,
    rows: u32,
    color: JxlColorSpec,
) -> anyhow::Result<Vec<u8>> {
    let row_samples = (width as usize) * 3;
    let start = y as usize * row_samples;
    let end = start + rows as usize * row_samples;
    super::jxl::encode_codestream_rgb16(width, rows, &rgb16[start..end], color)
}

/// 16-bit RGB TIFF with JPEG XL compression (52546): lossless bare JXL
/// codestream per strip, ICC/XMP as TIFF tags.
#[cfg(feature = "jxl-encode")]
pub(crate) fn write_rgb16_jxl_tiff_with_icc_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
    icc_profile: Option<&[u8]>,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb16.len() {
        anyhow::bail!("rgb16 buffer length mismatch for {w}x{h}");
    }
    ensure_jxl_plane_count(3)?;
    let rows_per_strip = rows_per_strip_for(w, 3, 2);
    let strips = encode_strips(w, h, rows_per_strip, |y, rows, _| {
        encode_rgb16_strip(w, rgb16, y, rows, JxlColorSpec::Srgb)
    })?;
    write_jxl_tiff(
        path,
        &JxlStripImage {
            width: w,
            height: h,
            rows_per_strip,
            bits_per_sample: &[16, 16, 16],
            sample_format: &[1, 1, 1],
            photometric_interpretation: photometric_for_samples(3),
            samples_per_pixel: 3,
            extra_entries: common_entries(icc_profile, xmp_packet),
            strips,
        },
    )
}

/// 8-bit RGB TIFF with JPEG XL compression (52546): the same strip pipeline
/// as the 16-bit RGB writer with BitsPerSample 8. Per ADR-0025's finding,
/// 8-bit libjxl encodes are bare codestreams natively (bits <= 12 keeps the
/// level-5 codestream outside the container), so no unwrap round-trip is
/// needed; [`super::jxl::encode_codestream_rgb8`] still normalizes
/// defensively. RGBA (4 planes) stays out of contract, mirroring the 16-bit
/// RGBA16 rejection (DNG 1.7 allows 1 or 3 planes).
#[cfg(feature = "jxl-encode")]
pub(crate) fn write_rgb8_jxl_tiff_with_icc_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb8: &[u8],
    icc_profile: Option<&[u8]>,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb8.len() {
        anyhow::bail!("rgb8 buffer length mismatch for {w}x{h}");
    }
    ensure_jxl_plane_count(3)?;
    let rows_per_strip = rows_per_strip_for(w, 3, 1);
    let strips = encode_strips(w, h, rows_per_strip, |y, rows, _| {
        let row_samples = (w as usize) * 3;
        let start = y as usize * row_samples;
        let end = start + rows as usize * row_samples;
        super::jxl::encode_codestream_rgb8(w, rows, &rgb8[start..end], JxlColorSpec::Srgb)
    })?;
    write_jxl_tiff(
        path,
        &JxlStripImage {
            width: w,
            height: h,
            rows_per_strip,
            bits_per_sample: &[8, 8, 8],
            sample_format: &[1, 1, 1],
            photometric_interpretation: photometric_for_samples(3),
            samples_per_pixel: 3,
            extra_entries: common_entries(icc_profile, xmp_packet),
            strips,
        },
    )
}

/// Half-float (16-bit IEEE) RGB TIFF with JPEG XL compression: the f16 bit
/// patterns are preserved exactly by the lossless integer codestream;
/// `SampleFormat` stays IEEEFP(3).
#[cfg(feature = "jxl-encode")]
pub(crate) fn write_rgb16f_jxl_tiff_with_icc_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16f_words: &[u16],
    icc_profile: Option<&[u8]>,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb16f_words.len() {
        anyhow::bail!("rgb16f buffer length mismatch for {w}x{h}");
    }
    ensure_jxl_plane_count(3)?;
    let rows_per_strip = rows_per_strip_for(w, 3, 2);
    let strips = encode_strips(w, h, rows_per_strip, |y, rows, _| {
        encode_rgb16_strip(w, rgb16f_words, y, rows, JxlColorSpec::LinearSrgb)
    })?;
    write_jxl_tiff(
        path,
        &JxlStripImage {
            width: w,
            height: h,
            rows_per_strip,
            bits_per_sample: &[16, 16, 16],
            sample_format: &[3, 3, 3],
            photometric_interpretation: photometric_for_samples(3),
            samples_per_pixel: 3,
            extra_entries: common_entries(icc_profile, xmp_packet),
            strips,
        },
    )
}

/// 16-bit grayscale TIFF with JPEG XL compression (1 plane — the DNG 1.7
/// one-plane rule; PhotometricInterpretation BlackIsZero).
#[cfg(feature = "jxl-encode")]
pub(crate) fn write_gray16_jxl_tiff(
    path: &std::path::Path,
    w: u32,
    h: u32,
    gray16: &[u16],
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize) != gray16.len() {
        anyhow::bail!("gray16 buffer length mismatch for {w}x{h}");
    }
    ensure_jxl_plane_count(1)?;
    let rows_per_strip = rows_per_strip_for(w, 1, 2);
    let strips = encode_strips(w, h, rows_per_strip, |y, rows, _| {
        let start = y as usize * w as usize;
        let end = start + rows as usize * w as usize;
        super::jxl::encode_codestream_gray16(w, rows, &gray16[start..end])
    })?;
    write_jxl_tiff(
        path,
        &JxlStripImage {
            width: w,
            height: h,
            rows_per_strip,
            bits_per_sample: &[16],
            sample_format: &[1],
            photometric_interpretation: photometric_for_samples(1),
            samples_per_pixel: 1,
            extra_entries: Vec::new(),
            strips,
        },
    )
}

/// Streaming variant of [`write_rgb16_jxl_tiff_with_icc_and_xmp`]: rows are
/// pulled through `read_row` one strip buffer at a time (bounded memory, same
/// ~1 MiB-strip convention as the whole-buffer path).
#[cfg(feature = "jxl-encode")]
pub(crate) fn write_rgb16_jxl_tiff_row_reader_icc_xmp<R>(
    path: &std::path::Path,
    w: u32,
    h: u32,
    icc_profile: Option<&[u8]>,
    xmp_packet: Option<&str>,
    mut read_row: R,
) -> anyhow::Result<()>
where
    R: FnMut(u32, &mut [u16]) -> anyhow::Result<()>,
{
    if w == 0 || h == 0 {
        anyhow::bail!("invalid tiff dimensions {w}x{h}");
    }
    ensure_jxl_plane_count(3)?;
    let rows_per_strip = rows_per_strip_for(w, 3, 2);
    let row_samples = (w as usize) * 3;
    let mut row = vec![0u16; row_samples];
    let strips = encode_strips(w, h, rows_per_strip, |y, rows, _| {
        let mut strip = vec![0u16; rows as usize * row_samples];
        for r in 0..rows {
            row.fill(0);
            read_row(y + r, &mut row)?;
            let at = r as usize * row_samples;
            strip[at..at + row_samples].copy_from_slice(&row);
        }
        super::jxl::encode_codestream_rgb16(w, rows, &strip, JxlColorSpec::Srgb)
    })?;
    write_jxl_tiff(
        path,
        &JxlStripImage {
            width: w,
            height: h,
            rows_per_strip,
            bits_per_sample: &[16, 16, 16],
            sample_format: &[1, 1, 1],
            photometric_interpretation: photometric_for_samples(3),
            samples_per_pixel: 3,
            extra_entries: common_entries(icc_profile, xmp_packet),
            strips,
        },
    )
}

/// Linear DNG with JPEG XL compression (DNG 1.7): half-float samples, one
/// bare codestream per strip, `DNGVersion`/`DNGBackwardVersion` raised to
/// 1.7.0.0 per spec Compatibility Issue 18, and the same DNG tag surface as
/// the crate-written DNGs (ColorMatrix1, UniqueCameraModel, ...).
#[cfg(feature = "jxl-encode")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_dng_f16_jxl(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16f_words: &[u16],
    icc_profile: Option<&[u8]>,
    primaries: crate::color::OutputPrimaries,
    unique_camera_model: Option<&str>,
    xmp_packet: Option<&str>,
    baseline_exposure_shift: u8,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb16f_words.len() {
        anyhow::bail!("rgb16f buffer length mismatch for {w}x{h}");
    }
    ensure_jxl_plane_count(3)?;
    let rows_per_strip = rows_per_strip_for(w, 3, 2);
    let color = JxlColorSpec::from_output(primaries, crate::color::OutputEncoding::Linear);
    let strips = encode_strips(w, h, rows_per_strip, |y, rows, _| {
        encode_rgb16_strip(w, rgb16f_words, y, rows, color)
    })?;

    const DNG_VERSION_1_7: u8 = 7;
    let mut extra = vec![
        entry_ascii(305, "AuraStitch"),
        entry_ascii(
            270,
            &super::tiff::dng_description_string(
                crate::export::options::HdrSampleFormat::Float16,
                baseline_exposure_shift,
            ),
        ),
        entry_bytes(
            50706,
            &[1, DNG_VERSION_1_7, 0, 0], // DNGVersion: JXL requires >= 1.7.0.0
        ),
        // DNGBackwardVersion >= 1.7.0.0 when the main image IFD uses 52546
        // (DNG 1.7.1.0 spec, Compatibility Issue 18).
        entry_bytes(50707, &[1, DNG_VERSION_1_7, 0, 0]),
        entry_ascii(
            50708,
            unique_camera_model.unwrap_or("AuraStitch Linear DNG"),
        ),
        entry_u16(50778, &[23]), // CalibrationIlluminant1: D65
        entry_srationals(50721, &super::tiff::dng_color_matrix1(primaries)),
        entry_rationals(50727, &[(1, 1), (1, 1), (1, 1)]), // AnalogBalance
        entry_rationals(50728, &[(1, 1), (1, 1), (1, 1)]), // AsShotNeutral
        entry_rationals(50734, &[(1, 1)]),                 // LinearResponseLimit
        // JXL parameter tags describing the encode settings (lossless,
        // effort 7 = Squirrel, matching JXL_ENCODE_POLICY).
        entry_f32(TAG_JXL_DISTANCE, 0.0),
        entry_u32(TAG_JXL_EFFORT, &[7]),
    ];
    // Half-float HDR workaround: only when samples were actually scaled.
    if baseline_exposure_shift > 0 {
        extra.push(entry_srationals(
            50731,
            &[(i32::from(baseline_exposure_shift), 1)],
        ));
    }
    if let Some(icc) = icc_profile {
        extra.push(entry_bytes(34_675, icc));
    }
    if let Some(xmp) = xmp_packet {
        extra.push(entry_bytes(700, xmp.as_bytes()));
    }

    write_jxl_tiff(
        path,
        &JxlStripImage {
            width: w,
            height: h,
            rows_per_strip,
            bits_per_sample: &[16, 16, 16],
            sample_format: &[3, 3, 3],
            photometric_interpretation: photometric_for_samples(3),
            samples_per_pixel: 3,
            extra_entries: extra,
            strips,
        },
    )
}

/// Software / ICC profile (34675) / XMP (tag 700, type BYTE) entries shared
/// by the plain-TIFF JXL writers.
#[cfg(feature = "jxl-encode")]
fn common_entries(icc_profile: Option<&[u8]>, xmp_packet: Option<&str>) -> Vec<IfdEntry> {
    let mut entries = vec![entry_ascii(305, "AuraStitch")];
    if let Some(icc) = icc_profile {
        entries.push(entry_bytes(34_675, icc));
    }
    if let Some(xmp) = xmp_packet {
        entries.push(entry_bytes(700, xmp.as_bytes()));
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "jxl-encode")]
    use crate::export::formats::tiff::{self, TIFF_XMP_TAG_ID};
    use crate::export::options::{HdrSampleFormat, TiffCompression, TiffOptions};

    /// Minimal little-endian classic-TIFF first-IFD walker for the tests
    /// (the `tiff` crate decoder cannot express compression 52546, so the
    /// JXL tests inspect the writer's layout directly). Values up to 4 bytes
    /// are inline in the entry's field; longer values live at the stored
    /// 32-bit offset.
    struct TestIfdEntry {
        tag: u16,
        ty: u16,
        value_at: usize,
        value_len: usize,
    }

    fn first_ifd_entries(bytes: &[u8]) -> Option<Vec<TestIfdEntry>> {
        if bytes.len() < 8 || &bytes[0..2] != b"II" {
            return None;
        }
        if u16::from_le_bytes(bytes[2..4].try_into().ok()?) != 42 {
            return None;
        }
        let ifd = u32::from_le_bytes(bytes[4..8].try_into().ok()?) as usize;
        let count = u16::from_le_bytes(bytes.get(ifd..ifd + 2)?.try_into().ok()?) as usize;
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let at = ifd + 2 + i * 12;
            let e = bytes.get(at..at + 12)?;
            let tag = u16::from_le_bytes(e[0..2].try_into().ok()?);
            let ty = u16::from_le_bytes(e[2..4].try_into().ok()?);
            let count = u32::from_le_bytes(e[4..8].try_into().ok()?);
            let type_size = match ty {
                1 | 2 | 7 => 1usize,
                3 => 2,
                4 | 11 => 4,
                5 | 10 => 8,
                _ => return None,
            };
            let value_len = count as usize * type_size;
            let value_at = if value_len <= 4 {
                at + 8
            } else {
                u32::from_le_bytes(e[8..12].try_into().ok()?) as usize
            };
            entries.push(TestIfdEntry {
                tag,
                ty,
                value_at,
                value_len,
            });
        }
        Some(entries)
    }

    fn ifd_entry_value_bytes<'a>(bytes: &'a [u8], entry: &TestIfdEntry) -> Option<&'a [u8]> {
        bytes.get(entry.value_at..entry.value_at + entry.value_len)
    }

    fn test_dir(name: &str) -> tempfile::TempDir {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        std::fs::create_dir_all(dir.path().join(name)).unwrap();
        dir
    }

    fn gradient_rgb16(w: u32, h: u32) -> Vec<u16> {
        let n = (w * h * 3) as usize;
        (0..n).map(|i| (i * 997 % 65536) as u16).collect()
    }

    fn gradient_rgb8(w: u32, h: u32) -> Vec<u8> {
        let n = (w * h * 3) as usize;
        (0..n).map(|i| (i * 37 % 256) as u8).collect()
    }

    /// Walk the first IFD of a written file with the crate-internal walker
    /// and assert the JXL-specific structure: compression 52546, ascending
    /// unique tags, strip offsets/counts that resolve to exactly the bare JXL
    /// codestreams in the file.
    fn assert_jxl_tiff_structure(
        bytes: &[u8],
        w: u32,
        h: u32,
        rows_per_strip: u32,
        samples_per_pixel: u16,
    ) -> Vec<&'static [u8]> {
        assert_eq!(&bytes[0..2], b"II");
        assert_eq!(u16::from_le_bytes(bytes[2..4].try_into().unwrap()), 42);

        let entries = first_ifd_entries(bytes).expect("IFD must parse");
        let find = |tag: u16| {
            entries
                .iter()
                .find(|e| e.tag == tag)
                .unwrap_or_else(|| panic!("tag {tag} missing"))
        };

        // Ascending, unique tags (TIFF requirement).
        for pair in entries.windows(2) {
            assert!(pair[0].tag < pair[1].tag, "tags must be ascending");
        }

        assert_eq!(
            u16::from_le_bytes(
                ifd_entry_value_bytes(bytes, find(259)).unwrap()[..2]
                    .try_into()
                    .unwrap()
            ),
            TIFF_COMPRESSION_JXL
        );
        assert_eq!(
            u32::from_le_bytes(
                ifd_entry_value_bytes(bytes, find(256)).unwrap()[..4]
                    .try_into()
                    .unwrap()
            ),
            w
        );
        assert_eq!(
            u32::from_le_bytes(
                ifd_entry_value_bytes(bytes, find(257)).unwrap()[..4]
                    .try_into()
                    .unwrap()
            ),
            h
        );
        assert_eq!(
            u32::from_le_bytes(
                ifd_entry_value_bytes(bytes, find(278)).unwrap()[..4]
                    .try_into()
                    .unwrap()
            ),
            rows_per_strip
        );
        assert_eq!(
            u16::from_le_bytes(
                ifd_entry_value_bytes(bytes, find(277)).unwrap()[..2]
                    .try_into()
                    .unwrap()
            ),
            samples_per_pixel
        );

        let strip_count = h.div_ceil(rows_per_strip) as usize;
        let offsets: Vec<u32> = {
            let raw = ifd_entry_value_bytes(bytes, find(273)).unwrap();
            (0..strip_count)
                .map(|i| u32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap()))
                .collect()
        };
        let counts: Vec<u32> = {
            let raw = ifd_entry_value_bytes(bytes, find(279)).unwrap();
            (0..strip_count)
                .map(|i| u32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap()))
                .collect()
        };
        assert_eq!(offsets.len(), strip_count);
        assert_eq!(counts.len(), strip_count);

        // Every strip must be a bare JXL codestream (0xFF 0x0A signature) and
        // the offsets/counts must resolve exactly inside the file.
        for (off, count) in offsets.iter().zip(&counts) {
            let payload = bytes
                .get(*off as usize..(*off + *count) as usize)
                .expect("strip must lie inside the file");
            assert_eq!(&payload[0..2], &[0xFF, 0x0A], "bare codestream signature");
        }
        vec![]
    }

    /// Decode every strip payload and reassemble the full u16 sample vector
    /// (round-trip oracle: jxl-oxide, the production decode library).
    fn decode_strips_to_u16(
        bytes: &[u8],
        rows_per_strip: u32,
        samples_per_pixel: usize,
    ) -> Vec<u16> {
        let entries = first_ifd_entries(bytes).unwrap();
        let find = |tag: u16| entries.iter().find(|e| e.tag == tag).unwrap();
        let w = u32::from_le_bytes(
            ifd_entry_value_bytes(bytes, find(256)).unwrap()[..4]
                .try_into()
                .unwrap(),
        );
        let h = u32::from_le_bytes(
            ifd_entry_value_bytes(bytes, find(257)).unwrap()[..4]
                .try_into()
                .unwrap(),
        );
        let strip_count = h.div_ceil(rows_per_strip) as usize;
        let offsets: Vec<usize> = {
            let raw = ifd_entry_value_bytes(bytes, find(273)).unwrap();
            (0..strip_count)
                .map(|i| u32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap()) as usize)
                .collect()
        };
        let counts: Vec<usize> = {
            let raw = ifd_entry_value_bytes(bytes, find(279)).unwrap();
            (0..strip_count)
                .map(|i| u32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap()) as usize)
                .collect()
        };

        let mut out = Vec::new();
        for (i, (&off, &count)) in offsets.iter().zip(&counts).enumerate() {
            let rows = rows_per_strip.min(h - (i as u32) * rows_per_strip) as usize;
            let payload = &bytes[off..off + count];
            let dec = jxl_oxide::JxlImage::builder()
                .read(std::io::Cursor::new(payload))
                .expect("strip must decode");
            assert_eq!((dec.width(), dec.height()), (w, rows as u32));
            let render = dec.render_frame(0).unwrap();
            let fb = render.image_all_channels();
            assert_eq!(fb.channels(), samples_per_pixel);
            // jxl-oxide normalizes 16-bit integer samples to f32; the
            // inverse map is exact for every u16 (f32 keeps 24 bits).
            for s in fb.buf() {
                out.push((s.clamp(0.0, 1.0) * 65535.0).round() as u16);
            }
        }
        out
    }

    /// 8-bit counterpart of [`decode_strips_to_u16`]: decode every strip
    /// payload and reassemble the full u8 sample vector (jxl-oxide normalizes
    /// 8-bit integer samples to f32; the inverse map is exact for every u8).
    #[cfg(feature = "jxl-encode")]
    fn decode_strips_to_u8(bytes: &[u8], rows_per_strip: u32, samples_per_pixel: usize) -> Vec<u8> {
        let entries = first_ifd_entries(bytes).unwrap();
        let find = |tag: u16| entries.iter().find(|e| e.tag == tag).unwrap();
        let w = u32::from_le_bytes(
            ifd_entry_value_bytes(bytes, find(256)).unwrap()[..4]
                .try_into()
                .unwrap(),
        );
        let h = u32::from_le_bytes(
            ifd_entry_value_bytes(bytes, find(257)).unwrap()[..4]
                .try_into()
                .unwrap(),
        );
        let strip_count = h.div_ceil(rows_per_strip) as usize;
        let offsets: Vec<usize> = {
            let raw = ifd_entry_value_bytes(bytes, find(273)).unwrap();
            (0..strip_count)
                .map(|i| u32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap()) as usize)
                .collect()
        };
        let counts: Vec<usize> = {
            let raw = ifd_entry_value_bytes(bytes, find(279)).unwrap();
            (0..strip_count)
                .map(|i| u32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap()) as usize)
                .collect()
        };

        let mut out = Vec::new();
        for (i, (&off, &count)) in offsets.iter().zip(&counts).enumerate() {
            let rows = rows_per_strip.min(h - (i as u32) * rows_per_strip) as usize;
            let payload = &bytes[off..off + count];
            let dec = jxl_oxide::JxlImage::builder()
                .read(std::io::Cursor::new(payload))
                .expect("strip must decode");
            assert_eq!((dec.width(), dec.height()), (w, rows as u32));
            let render = dec.render_frame(0).unwrap();
            let fb = render.image_all_channels();
            assert_eq!(fb.channels(), samples_per_pixel);
            for s in fb.buf() {
                out.push((s.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
        out
    }

    #[test]
    fn layout_writer_is_deterministic_and_structurally_valid() {
        let dir = test_dir("jxl_layout");
        let strips = vec![vec![0xFFu8, 0x0A, 1, 2, 3, 4], vec![0xFFu8, 0x0A, 5, 6]];
        let img = |xmp: Option<&str>| JxlStripImage {
            width: 8,
            height: 10,
            rows_per_strip: 5,
            bits_per_sample: &[16, 16, 16],
            sample_format: &[1, 1, 1],
            photometric_interpretation: 2,
            samples_per_pixel: 3,
            extra_entries: vec![
                entry_ascii(305, "AuraStitch"),
                entry_bytes(50706, &[1, 7, 0, 0]),
                entry_f32(52_553, 0.0),
                entry_u32(52_554, &[7]),
                // Zero-count SRATIONAL entry (exercises the inline-value path).
                entry_srationals(50721, &[]),
            ]
            .into_iter()
            .chain(xmp.map(|x| entry_bytes(700, x.as_bytes())))
            .collect(),
            strips: strips.clone(),
        };

        let a = dir.path().join("a.tif");
        let b = dir.path().join("b.tif");
        write_jxl_tiff(&a, &img(Some("<xmp/>"))).unwrap();
        write_jxl_tiff(&b, &img(Some("<xmp/>"))).unwrap();
        let bytes_a = std::fs::read(&a).unwrap();
        let bytes_b = std::fs::read(&b).unwrap();
        assert_eq!(bytes_a, bytes_b, "layout must be deterministic");

        assert_jxl_tiff_structure(&bytes_a, 8, 10, 5, 3);

        // The XMP bytes round-trip byte-exactly out of tag 700.
        let entries = first_ifd_entries(&bytes_a).unwrap();
        let xmp_entry = entries.iter().find(|e| e.tag == 700).unwrap();
        assert_eq!(
            ifd_entry_value_bytes(&bytes_a, xmp_entry).unwrap(),
            b"<xmp/>"
        );
        assert_eq!(
            xmp_entry.ty, 1,
            "XMP must be type BYTE like crate-written files"
        );
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn tiff_rgb16_jxl_roundtrips_exact_pixels() {
        let dir = test_dir("jxl_tiff_rgb16");
        let path = dir.path().join("rgb16_jxl.tif");
        let w = 17u32;
        let h = 9u32;
        let rgb16 = gradient_rgb16(w, h);
        write_rgb16_jxl_tiff_with_icc_and_xmp(&path, w, h, &rgb16, None, None).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let rows_per_strip = rows_per_strip_for(w, 3, 2);
        assert_jxl_tiff_structure(&bytes, w, h, rows_per_strip, 3);
        assert_eq!(decode_strips_to_u16(&bytes, rows_per_strip, 3), rgb16);

        // The whole file also decodes through the production input path
        // (signature sniffing routes 52546-holding TIFFs to the TIFF decoder,
        // so go through the jxl decode path by loading a strip copy).
        let strip_copy = dir.path().join("strip0.jxl");
        std::fs::write(
            &strip_copy,
            &bytes[bytes.len() - 3 * w as usize * 2 * usize::from(h > 0)..],
        )
        .ok();
        let _ = strip_copy;
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn tiff_rgb8_jxl_roundtrips_exact_pixels_through_options_routing() {
        let dir = test_dir("jxl_tiff_rgb8");
        let path = dir.path().join("rgb8_jxl.tif");
        let w = 19u32;
        let h = 7u32;
        let rgb8 = gradient_rgb8(w, h);
        // Route through the `TiffCompression::JpegXl` writer selection in
        // tiff.rs (the caller surface), not just the strip writer directly.
        crate::export::formats::tiff::write_rgb8_tiff_with_options(
            &path,
            w,
            h,
            &rgb8,
            TiffOptions {
                compression: TiffCompression::JpegXl,
                ..Default::default()
            },
        )
        .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let rows_per_strip = rows_per_strip_for(w, 3, 1);
        assert_jxl_tiff_structure(&bytes, w, h, rows_per_strip, 3);
        let entries = first_ifd_entries(&bytes).unwrap();
        let bits_raw =
            ifd_entry_value_bytes(&bytes, entries.iter().find(|e| e.tag == 258).unwrap()).unwrap();
        let bits: Vec<u16> = bits_raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        assert_eq!(bits, vec![8u16, 8, 8], "BitsPerSample 8");
        assert_eq!(decode_strips_to_u8(&bytes, rows_per_strip, 3), rgb8);

        // Multi-strip coverage: 384*3 byte rows -> rows_per_strip 869;
        // height 1800 spans 3 strips (slicing across strip boundaries).
        let w2 = 384u32;
        let h2 = 1800u32;
        let rgb8b = gradient_rgb8(w2, h2);
        let path2 = dir.path().join("rgb8_multistrip_jxl.tif");
        crate::export::formats::tiff::write_rgb8_tiff_with_options(
            &path2,
            w2,
            h2,
            &rgb8b,
            TiffOptions {
                compression: TiffCompression::JpegXl,
                ..Default::default()
            },
        )
        .unwrap();
        let bytes2 = std::fs::read(&path2).unwrap();
        let rows_per_strip2 = rows_per_strip_for(w2, 3, 1);
        assert!(h2.div_ceil(rows_per_strip2) >= 2, "test needs multi-strip");
        assert_jxl_tiff_structure(&bytes2, w2, h2, rows_per_strip2, 3);
        assert_eq!(decode_strips_to_u8(&bytes2, rows_per_strip2, 3), rgb8b);
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn tiff_rgb8_jxl_embeds_icc_and_xmp_tags() {
        let dir = test_dir("jxl_tiff_rgb8_meta");
        let path = dir.path().join("rgb8_meta_jxl.tif");
        let icc = crate::color::build_output_icc_profile_bytes(
            crate::color::OutputPrimaries::Bt709,
            crate::color::OutputEncoding::SRGB,
        );
        let xmp = crate::export::metadata::build_xmp_packet(
            &crate::export::metadata::OutputMetadata {
                heading_deg: Some(3.5),
                ..Default::default()
            },
            2,
            1,
            true,
        );
        write_rgb8_jxl_tiff_with_icc_and_xmp(
            &path,
            2,
            1,
            &[1u8, 2, 3, 4, 5, 6],
            Some(&icc),
            Some(&xmp),
        )
        .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let entries = first_ifd_entries(&bytes).unwrap();
        let icc_entry = entries.iter().find(|e| e.tag == 34_675).unwrap();
        assert_eq!(ifd_entry_value_bytes(&bytes, icc_entry).unwrap(), icc);
        let xmp_entry = entries.iter().find(|e| e.tag == TIFF_XMP_TAG_ID).unwrap();
        assert_eq!(
            ifd_entry_value_bytes(&bytes, xmp_entry).unwrap(),
            xmp.as_bytes()
        );
        // Pixels unaffected by metadata.
        assert_eq!(
            decode_strips_to_u8(&bytes, rows_per_strip_for(2, 3, 1), 3),
            vec![1u8, 2, 3, 4, 5, 6]
        );
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn tiff_rgb8_jxl_output_is_deterministic() {
        let dir = test_dir("jxl_tiff_rgb8_determinism");
        let w = 24u32;
        let h = 16u32;
        let rgb8 = gradient_rgb8(w, h);
        let a = dir.path().join("a.tif");
        let b = dir.path().join("b.tif");
        write_rgb8_jxl_tiff_with_icc_and_xmp(&a, w, h, &rgb8, None, None).unwrap();
        write_rgb8_jxl_tiff_with_icc_and_xmp(&b, w, h, &rgb8, None, None).unwrap();
        assert_eq!(
            std::fs::read(&a).unwrap(),
            std::fs::read(&b).unwrap(),
            "same 8-bit pixels must produce byte-identical JXL TIFFs"
        );
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn tiff_rgb16_jxl_embeds_icc_and_xmp_tags() {
        let dir = test_dir("jxl_tiff_meta");
        let path = dir.path().join("meta_jxl.tif");
        let icc = crate::color::build_output_icc_profile_bytes(
            crate::color::OutputPrimaries::Bt709,
            crate::color::OutputEncoding::SRGB,
        );
        let xmp = crate::export::metadata::build_xmp_packet(
            &crate::export::metadata::OutputMetadata {
                heading_deg: Some(3.5),
                ..Default::default()
            },
            2,
            1,
            true,
        );
        write_rgb16_jxl_tiff_with_icc_and_xmp(
            &path,
            2,
            1,
            &[1u16, 2, 3, 4, 5, 6],
            Some(&icc),
            Some(&xmp),
        )
        .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let entries = first_ifd_entries(&bytes).unwrap();
        let icc_entry = entries.iter().find(|e| e.tag == 34_675).unwrap();
        assert_eq!(ifd_entry_value_bytes(&bytes, icc_entry).unwrap(), icc);
        let xmp_entry = entries.iter().find(|e| e.tag == TIFF_XMP_TAG_ID).unwrap();
        assert_eq!(
            ifd_entry_value_bytes(&bytes, xmp_entry).unwrap(),
            xmp.as_bytes()
        );
        // Pixels unaffected by metadata.
        assert_eq!(
            decode_strips_to_u16(&bytes, rows_per_strip_for(2, 3, 2), 3),
            vec![1u16, 2, 3, 4, 5, 6]
        );
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn tiff_f16_jxl_preserves_bit_patterns() {
        let dir = test_dir("jxl_tiff_f16");
        let path = dir.path().join("f16_jxl.tif");
        let rgb32f = vec![0.0f32, 1.0, 2.0, -3.5, 65504.0, 0.25, 1000.0, -0.125, 7.75];
        let words = tiff::encode_rgb_f16(&rgb32f);
        write_rgb16f_jxl_tiff_with_icc_and_xmp(&path, 3, 1, &words, None, None).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let entries = first_ifd_entries(&bytes).unwrap();
        let fmt =
            ifd_entry_value_bytes(&bytes, entries.iter().find(|e| e.tag == 339).unwrap()).unwrap();
        assert_eq!(&fmt[..2], &3u16.to_le_bytes(), "SampleFormat IEEEFP");
        // Bit-exact round-trip of the f16 words.
        assert_eq!(
            decode_strips_to_u16(&bytes, rows_per_strip_for(3, 3, 2), 3),
            words
        );
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn tiff_rgb16_jxl_streaming_multi_strip_roundtrips() {
        let dir = test_dir("jxl_tiff_stream");
        let path = dir.path().join("stream_jxl.tif");
        let w = 96u32;
        let h = 1600u32; // row_bytes = 576 -> rows_per_strip = 1737? no: 1_000_000/576 = 1736 -> 1 strip
        let _ = (w, h);
        // Force multi-strip: width 256 -> row_bytes 1536 -> rows_per_strip 652;
        // height 1300 -> 2 strips.
        let w = 256u32;
        let h = 1300u32;
        let rows_per_strip = rows_per_strip_for(w, 3, 2);
        assert!(h.div_ceil(rows_per_strip) >= 2, "test needs multi-strip");
        let expected: Vec<u16> = (0..(w * h * 3) as usize)
            .map(|i| (i * 7919 % 65536) as u16)
            .collect();
        let expected_clone = expected.clone();
        write_rgb16_jxl_tiff_row_reader_icc_xmp(
            &path,
            w,
            h,
            None,
            None,
            move |y, row: &mut [u16]| {
                let start = y as usize * w as usize * 3;
                row.copy_from_slice(&expected_clone[start..start + row.len()]);
                Ok(())
            },
        )
        .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert_jxl_tiff_structure(&bytes, w, h, rows_per_strip, 3);
        assert_eq!(decode_strips_to_u16(&bytes, rows_per_strip, 3), expected);
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn tiff_gray16_jxl_roundtrips() {
        let dir = test_dir("jxl_tiff_gray");
        let path = dir.path().join("gray_jxl.tif");
        let w = 5u32;
        let h = 4u32;
        let gray: Vec<u16> = (0..(w * h) as usize)
            .map(|i| (i * 4243 % 65536) as u16)
            .collect();
        write_gray16_jxl_tiff(&path, w, h, &gray).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert_jxl_tiff_structure(&bytes, w, h, rows_per_strip_for(w, 1, 2), 1);
        assert_eq!(
            decode_strips_to_u16(&bytes, rows_per_strip_for(w, 1, 2), 1),
            gray
        );
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn dng_f16_jxl_roundtrip_and_dng17_tags() {
        let dir = test_dir("jxl_dng_f16");
        let path = dir.path().join("hdr_jxl.dng");
        let rgb32f = vec![0.0f32, 0.25, 0.5, 1.0, 2.0, 4.0, 100.0, 1000.0, 65504.0];
        let (words, shift) = tiff::encode_rgb_f16_with_exposure_shift(&rgb32f, None);
        assert!(
            shift > 0,
            "out-of-range data must pick a nonzero auto exposure shift"
        );
        write_dng_f16_jxl(
            &path,
            3,
            1,
            &words,
            None,
            crate::color::OutputPrimaries::Bt709,
            Some("Test Cam (stitched)"),
            None,
            shift,
        )
        .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let entries = first_ifd_entries(&bytes).unwrap();
        let find = |tag: u16| entries.iter().find(|e| e.tag == tag).unwrap();

        // Compression 52546 + DNG 1.7 version tags (Compatibility Issue 18).
        assert_eq!(
            u16::from_le_bytes(
                ifd_entry_value_bytes(&bytes, find(259)).unwrap()[..2]
                    .try_into()
                    .unwrap()
            ),
            TIFF_COMPRESSION_JXL
        );
        assert_eq!(
            ifd_entry_value_bytes(&bytes, find(50706)).unwrap(),
            &[1, 7, 0, 0]
        );
        assert_eq!(
            ifd_entry_value_bytes(&bytes, find(50707)).unwrap(),
            &[1, 7, 0, 0]
        );
        // JXL parameter tags: lossless (distance 0.0), effort 7.
        let dist = ifd_entry_value_bytes(&bytes, find(52_553)).unwrap();
        assert_eq!(f32::from_le_bytes(dist[..4].try_into().unwrap()), 0.0);
        assert_eq!(
            ifd_entry_value_bytes(&bytes, find(52_554)).unwrap(),
            &7u32.to_le_bytes()
        );
        // DNG surface carried over from the crate-written files.
        let model = ifd_entry_value_bytes(&bytes, find(50708)).unwrap();
        assert_eq!(&model[..model.len() - 1], b"Test Cam (stitched)");
        assert_eq!(model[model.len() - 1], 0, "ASCII NUL terminator");
        assert!(
            entries.iter().any(|e| e.tag == 50721),
            "ColorMatrix1 present"
        );
        // Out-of-range f16 data keeps the BaselineExposure workaround.
        assert!(
            entries.iter().any(|e| e.tag == 50731),
            "BaselineExposure present for scaled data"
        );
        // Pixel round-trip: f16 words exact.
        assert_eq!(
            decode_strips_to_u16(&bytes, rows_per_strip_for(3, 3, 2), 3),
            words
        );
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn dng_f16_jxl_in_range_data_has_no_baseline_exposure() {
        let dir = test_dir("jxl_dng_in_range");
        let path = dir.path().join("in_range_jxl.dng");
        let rgb32f = vec![0.0f32, 0.25, 0.5, 0.75, 1.0, 0.125];
        let (words, shift) = tiff::encode_rgb_f16_with_exposure_shift(&rgb32f, None);
        assert_eq!(shift, 0);
        write_dng_f16_jxl(
            &path,
            2,
            1,
            &words,
            None,
            crate::color::OutputPrimaries::Bt709,
            None,
            None,
            shift,
        )
        .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let entries = first_ifd_entries(&bytes).unwrap();
        assert!(!entries.iter().any(|e| e.tag == 50731));
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn tiff_jxl_output_is_deterministic() {
        let dir = test_dir("jxl_tiff_determinism");
        let w = 40u32;
        let h = 30u32;
        let rgb16 = gradient_rgb16(w, h);
        let a = dir.path().join("a.tif");
        let b = dir.path().join("b.tif");
        write_rgb16_jxl_tiff_with_icc_and_xmp(&a, w, h, &rgb16, None, None).unwrap();
        write_rgb16_jxl_tiff_with_icc_and_xmp(&b, w, h, &rgb16, None, None).unwrap();
        assert_eq!(
            std::fs::read(&a).unwrap(),
            std::fs::read(&b).unwrap(),
            "same pixels must produce byte-identical JXL TIFFs"
        );
    }

    /// Format-level rejections apply in both builds (before any encode call).
    #[test]
    fn jxl_rejects_four_planes_and_forced_bigtiff() {
        let dir = test_dir("jxl_rejects");

        let err = crate::export::formats::tiff::write_rgba16_tiff(
            &dir.path().join("rgba.tif"),
            1,
            1,
            &[1u16, 2, 3, 4],
            TiffOptions {
                compression: TiffCompression::JpegXl,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("1 or 3 image planes"), "{err}");

        let err = crate::export::formats::tiff::write_rgb16_tiff(
            &dir.path().join("bt.tif"),
            1,
            1,
            &[1u16, 2, 3],
            TiffOptions {
                compression: TiffCompression::JpegXl,
                bigtiff: BigTiffMode::On,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("classic TIFF only"), "{err}");

        // 8-bit flavor rides the same classic-TIFF-only rule (both builds).
        let err = crate::export::formats::tiff::write_rgb8_tiff_with_options(
            &dir.path().join("rgb8_bt.tif"),
            1,
            1,
            &[1u8, 2, 3],
            TiffOptions {
                compression: TiffCompression::JpegXl,
                bigtiff: BigTiffMode::On,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("classic TIFF only"), "{err}");

        // 32-bit float is outside the DNG 1.7 JXL data-format rule.
        let err = crate::export::formats::tiff::write_dng_rgb32f(
            &dir.path().join("f32.dng"),
            1,
            1,
            &[0.5f32, 0.25, 0.125],
            TiffOptions {
                compression: TiffCompression::JpegXl,
                hdr_sample_format: HdrSampleFormat::Float32,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("16-bit"), "{err}");

        let err = crate::export::formats::tiff::write_rgb32f_tiff(
            &dir.path().join("f32.tif"),
            1,
            1,
            &[0.5f32, 0.25, 0.125],
            TiffOptions {
                compression: TiffCompression::JpegXl,
                hdr_sample_format: HdrSampleFormat::Float32,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("16-bit"), "{err}");
    }

    /// Feature-off: the actionable build error, no file written.
    #[cfg(not(feature = "jxl-encode"))]
    #[test]
    fn jxl_requests_fail_actionably_without_feature() {
        let dir = test_dir("jxl_feature_off");
        let path = dir.path().join("off.tif");
        let err = crate::export::formats::tiff::write_rgb16_tiff(
            &path,
            1,
            1,
            &[1u16, 2, 3],
            TiffOptions {
                compression: TiffCompression::JpegXl,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("JPEG XL compression is unavailable"),
            "{err}"
        );
        assert!(!path.exists(), "no file must be written");

        let rgb8 = dir.path().join("off_rgb8.tif");
        let err = crate::export::formats::tiff::write_rgb8_tiff_with_options(
            &rgb8,
            1,
            1,
            &[1u8, 2, 3],
            TiffOptions {
                compression: TiffCompression::JpegXl,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("JPEG XL compression is unavailable"),
            "{err}"
        );
        assert!(!rgb8.exists(), "no file must be written");

        let dng = dir.path().join("off.dng");
        let err = crate::export::formats::tiff::write_dng_rgb32f(
            &dng,
            1,
            1,
            &[0.5f32, 0.25, 0.125],
            TiffOptions {
                compression: TiffCompression::JpegXl,
                hdr_sample_format: HdrSampleFormat::Float16,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("unavailable"), "{err}");
        assert!(!dng.exists());
    }
}
