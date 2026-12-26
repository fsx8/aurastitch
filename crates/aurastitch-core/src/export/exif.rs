//! Native EXIF for panorama outputs.
//!
//! The reference source image's camera EXIF goes into the panorama:
//! IFD0 `Make`/`Model`/`Software` and the resolution, an EXIF IFD with
//! `FNumber`, ISO, `ExifVersion` 0230 and `DateTimeOriginal`/`Digitized`.
//! Viewers and photo
//! libraries date and place images from these tags, not from XMP. This
//! module builds that block and embeds it into finished files without
//! touching their pixel data:
//!
//! * JPEG: an `Exif\0\0` APP1 segment after SOI (and after a leading JFIF
//!   APP0);
//! * PNG: an `eXIf` chunk before the first `IDAT`;
//! * classic TIFF: the EXIF/GPS IFDs and a copy of IFD0 with the added tags
//!   are appended and the header is repointed (BigTIFF is left alone).

use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;

use anyhow::Context as _;

use crate::export::metadata::GpsMetadata;

/// The tags copied into an output.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OutputExif {
    pub make: Option<String>,
    pub model: Option<String>,
    pub software: String,
    /// `YYYY:MM:DD HH:MM:SS`.
    pub date_time_original: Option<String>,
    /// `+HH:MM` / `-HH:MM`.
    pub offset_time_original: Option<String>,
    pub f_number: Option<f64>,
    pub iso: Option<u32>,
    pub gps: Option<GpsMetadata>,
    pub resolution_ppi: Option<f64>,
}

impl OutputExif {
    /// True when there is nothing camera-specific to write.
    pub fn is_empty(&self) -> bool {
        self.make.is_none()
            && self.model.is_none()
            && self.date_time_original.is_none()
            && self.f_number.is_none()
            && self.iso.is_none()
            && self.gps.is_none()
    }
}

/// Converts an ISO 8601 capture time (`2011-04-22T06:58:14`, optionally with
/// fractional seconds and a `Z`/`±HH:MM` offset) to the EXIF date string and
/// offset.
pub fn exif_date_time(iso: &str) -> Option<(String, Option<String>)> {
    let b = iso.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let digits = [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18];
    if !digits.iter().all(|&i| b[i].is_ascii_digit())
        || b[4] != b'-'
        || b[7] != b'-'
        || !(b[10] == b'T' || b[10] == b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let date = format!(
        "{}:{}:{} {}",
        &iso[0..4],
        &iso[5..7],
        &iso[8..10],
        &iso[11..19]
    );
    let mut rest = &iso[19..];
    if let Some(stripped) = rest.strip_prefix('.') {
        rest = stripped.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let offset = match rest {
        "Z" => Some("+00:00".to_string()),
        r if r.len() == 6
            && (r.starts_with('+') || r.starts_with('-'))
            && r.as_bytes()[3] == b':' =>
        {
            Some(r.to_string())
        }
        _ => None,
    };
    Some((date, offset))
}

#[derive(Clone)]
enum Value {
    Ascii(String),
    Short(u16),
    Long(u32),
    /// BigTIFF LONG8 (sub-IFD pointers in BigTIFF files).
    Long8(u64),
    Rationals(Vec<(u32, u32)>),
    Undefined(Vec<u8>),
    Bytes(Vec<u8>),
}

impl Value {
    fn type_and_count(&self) -> (u16, u32) {
        match self {
            Value::Ascii(s) => (2, s.len() as u32 + 1),
            Value::Short(_) => (3, 1),
            Value::Long(_) => (4, 1),
            Value::Long8(_) => (16, 1),
            Value::Rationals(v) => (5, v.len() as u32),
            Value::Undefined(v) => (7, v.len() as u32),
            Value::Bytes(v) => (1, v.len() as u32),
        }
    }

    fn bytes(&self, le: bool) -> Vec<u8> {
        let u16b = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        let u32b = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        match self {
            Value::Ascii(s) => {
                let mut v = s.as_bytes().to_vec();
                v.push(0);
                v
            }
            Value::Short(s) => u16b(*s).to_vec(),
            Value::Long(l) => u32b(*l).to_vec(),
            Value::Long8(l) => {
                if le {
                    l.to_le_bytes().to_vec()
                } else {
                    l.to_be_bytes().to_vec()
                }
            }
            Value::Rationals(r) => r
                .iter()
                .flat_map(|&(n, d)| u32b(n).into_iter().chain(u32b(d)))
                .collect(),
            Value::Undefined(v) | Value::Bytes(v) => v.clone(),
        }
    }
}

const TAG_EXIF_IFD: u16 = 0x8769;
const TAG_GPS_IFD: u16 = 0x8825;

fn rational(v: f64, den: u32) -> (u32, u32) {
    (
        (v.abs() * den as f64).round().min(u32::MAX as f64) as u32,
        den,
    )
}

fn dms(deg: f64) -> Vec<(u32, u32)> {
    let deg = deg.abs();
    let d = deg.floor();
    let m = ((deg - d) * 60.0).floor();
    let s = ((deg - d) * 60.0 - m) * 60.0;
    vec![(d as u32, 1), (m as u32, 1), rational(s, 10_000)]
}

fn ascii(s: &str) -> Option<Value> {
    let s: String = s.chars().filter(|c| c.is_ascii() && *c != '\0').collect();
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(Value::Ascii(s))
}

fn ifd0_entries(e: &OutputExif) -> Vec<(u16, Value)> {
    let mut v = Vec::new();
    if let Some(make) = e.make.as_deref().and_then(ascii) {
        v.push((0x010f, make));
    }
    if let Some(model) = e.model.as_deref().and_then(ascii) {
        v.push((0x0110, model));
    }
    let ppi = e
        .resolution_ppi
        .filter(|p| p.is_finite() && *p > 0.0)
        .unwrap_or(300.0);
    v.push((0x011a, Value::Rationals(vec![rational(ppi, 100)])));
    v.push((0x011b, Value::Rationals(vec![rational(ppi, 100)])));
    v.push((0x0128, Value::Short(2)));
    if let Some(sw) = ascii(&e.software) {
        v.push((0x0131, sw));
    }
    v
}

fn exif_entries(e: &OutputExif) -> Vec<(u16, Value)> {
    let mut v = Vec::new();
    if let Some(f) = e.f_number.filter(|f| f.is_finite() && *f > 0.0) {
        v.push((0x829d, Value::Rationals(vec![rational(f, 10)])));
    }
    if let Some(iso) = e.iso.filter(|i| *i > 0) {
        v.push((0x8827, Value::Short(iso.min(65535) as u16)));
    }
    v.push((0x9000, Value::Undefined(b"0230".to_vec())));
    if let Some(dt) = e.date_time_original.as_deref().and_then(ascii) {
        v.push((0x9003, dt.clone()));
        v.push((0x9004, dt));
    }
    if let Some(off) = e.offset_time_original.as_deref().and_then(ascii) {
        v.push((0x9011, off));
    }
    v
}

fn gps_entries(gps: &GpsMetadata) -> Vec<(u16, Value)> {
    let mut v = vec![
        (0x0000, Value::Bytes(vec![2, 3, 0, 0])),
        (
            0x0001,
            Value::Ascii(if gps.lat_deg < 0.0 { "S" } else { "N" }.into()),
        ),
        (0x0002, Value::Rationals(dms(gps.lat_deg))),
        (
            0x0003,
            Value::Ascii(if gps.lon_deg < 0.0 { "W" } else { "E" }.into()),
        ),
        (0x0004, Value::Rationals(dms(gps.lon_deg))),
    ];
    if let Some(alt) = gps.alt_m.filter(|a| a.is_finite()) {
        v.push((0x0005, Value::Bytes(vec![u8::from(alt < 0.0)])));
        v.push((0x0006, Value::Rationals(vec![rational(alt, 100)])));
    }
    v
}

/// Serializes one IFD at `offset` (its entries sorted by tag) with its
/// out-of-line values right after it; returns the bytes.
fn write_ifd(entries: &mut [(u16, Value)], offset: u32, next: u32, le: bool) -> Vec<u8> {
    write_ifd_any(entries, u64::from(offset), u64::from(next), le, false)
}

/// One IFD at `offset`, classic (12-byte entries, 4-byte offsets) or
/// BigTIFF (20-byte entries, 8-byte counts and offsets).
fn write_ifd_any(
    entries: &mut [(u16, Value)],
    offset: u64,
    next: u64,
    le: bool,
    big: bool,
) -> Vec<u8> {
    entries.sort_by_key(|(tag, _)| *tag);
    let u16b = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
    let word = |v: u64| -> Vec<u8> {
        match (big, le) {
            (true, true) => v.to_le_bytes().to_vec(),
            (true, false) => v.to_be_bytes().to_vec(),
            (false, true) => (v as u32).to_le_bytes().to_vec(),
            (false, false) => (v as u32).to_be_bytes().to_vec(),
        }
    };
    let (count_len, entry_len, inline_len) = if big { (8, 20, 8) } else { (2, 12, 4) };
    let head_len = count_len + entry_len * entries.len() + inline_len;
    let mut head = Vec::with_capacity(head_len);
    let mut data: Vec<u8> = Vec::new();
    if big {
        head.extend(word(entries.len() as u64));
    } else {
        head.extend(u16b(entries.len() as u16));
    }
    for (tag, value) in entries.iter() {
        let (typ, count) = value.type_and_count();
        let bytes = value.bytes(le);
        head.extend(u16b(*tag));
        head.extend(u16b(typ));
        head.extend(word(u64::from(count)));
        if bytes.len() <= inline_len {
            let mut inline = bytes;
            inline.resize(inline_len, 0);
            head.extend(inline);
        } else {
            let at = offset + head_len as u64 + data.len() as u64;
            head.extend(word(at));
            data.extend(&bytes);
            if data.len() % 2 == 1 {
                data.push(0);
            }
        }
    }
    head.extend(word(next));
    head.extend(data);
    head
}

/// The standalone little-endian TIFF structure carried by JPEG APP1 and
/// PNG `eXIf`.
pub fn exif_tiff_block(e: &OutputExif) -> Vec<u8> {
    let mut out = b"II*\0".to_vec();
    out.extend(8u32.to_le_bytes());
    let mut ifd0 = ifd0_entries(e);
    // Two passes: pointer values are fixed-size, so the layout is known once
    // IFD0's size is known with placeholder pointers.
    ifd0.push((TAG_EXIF_IFD, Value::Long(0)));
    if e.gps.is_some() {
        ifd0.push((TAG_GPS_IFD, Value::Long(0)));
    }
    let ifd0_len = write_ifd(&mut ifd0.clone(), 8, 0, true).len() as u32;
    let exif_at = 8 + ifd0_len;
    let mut exif = exif_entries(e);
    let exif_bytes = write_ifd(&mut exif, exif_at, 0, true);
    let gps_at = exif_at + exif_bytes.len() as u32;
    for (tag, value) in ifd0.iter_mut() {
        match *tag {
            TAG_EXIF_IFD => *value = Value::Long(exif_at),
            TAG_GPS_IFD => *value = Value::Long(gps_at),
            _ => {}
        }
    }
    out.extend(write_ifd(&mut ifd0, 8, 0, true));
    out.extend(exif_bytes);
    if let Some(gps) = &e.gps {
        out.extend(write_ifd(&mut gps_entries(gps), gps_at, 0, true));
    }
    out
}

/// Largest TIFF block a JPEG APP1 segment holds (`0xFFFF` minus the length
/// field and the `Exif\0\0` marker).
const JPEG_EXIF_MAX: usize = 0xFFFF - 2 - 6;

/// Byte offset in a JPEG where the EXIF APP1 goes: after SOI, and after a
/// leading JFIF APP0.
fn jpeg_exif_insert_at(head: &[u8]) -> anyhow::Result<usize> {
    anyhow::ensure!(head.starts_with(&[0xFF, 0xD8]), "not a JPEG (no SOI)");
    let mut at = 2;
    if head.len() >= at + 4 && head[at] == 0xFF && head[at + 1] == 0xE0 {
        let len = u16::from_be_bytes([head[at + 2], head[at + 3]]) as usize;
        at += 2 + len;
    }
    Ok(at)
}

fn jpeg_has_exif(head: &[u8]) -> bool {
    let mut at = 2;
    while at + 4 <= head.len() && head[at] == 0xFF && (0xE0..=0xEF).contains(&head[at + 1]) {
        let len = u16::from_be_bytes([head[at + 2], head[at + 3]]) as usize;
        if head[at + 1] == 0xE1 && head[at + 4..].starts_with(b"Exif\0\0") {
            return true;
        }
        at += 2 + len;
    }
    false
}

/// Inserts the EXIF APP1 into JPEG bytes.
pub fn jpeg_insert_exif_app1(jpeg: &[u8], block: &[u8]) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(
        block.len() <= JPEG_EXIF_MAX,
        "EXIF block too large for APP1"
    );
    let at = jpeg_exif_insert_at(jpeg)?;
    let mut out = Vec::with_capacity(jpeg.len() + block.len() + 10);
    out.extend(&jpeg[..at]);
    out.extend(jpeg_app1_segment(block));
    out.extend(&jpeg[at..]);
    Ok(out)
}

fn jpeg_app1_segment(block: &[u8]) -> Vec<u8> {
    let mut seg = vec![0xFF, 0xE1];
    seg.extend(((block.len() + 8) as u16).to_be_bytes());
    seg.extend(b"Exif\0\0");
    seg.extend(block);
    seg
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut c = (data.len() as u32).to_be_bytes().to_vec();
    c.extend(kind);
    c.extend(data);
    let mut crc_input = kind.to_vec();
    crc_input.extend(data);
    c.extend(crc32(&crc_input).to_be_bytes());
    c
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Offset of the first chunk after IHDR in a PNG, and whether an `eXIf`
/// chunk precedes the first IDAT.
fn png_scan(head: &[u8]) -> anyhow::Result<(usize, bool)> {
    anyhow::ensure!(
        head.starts_with(b"\x89PNG\r\n\x1a\n"),
        "not a PNG (bad signature)"
    );
    let mut at = 8;
    let mut after_ihdr = None;
    while at + 8 <= head.len() {
        let len = u32::from_be_bytes(head[at..at + 4].try_into()?) as usize;
        let kind = &head[at + 4..at + 8];
        if kind == b"eXIf" {
            return Ok((after_ihdr.unwrap_or(at), true));
        }
        if kind == b"IDAT" {
            break;
        }
        at += 12 + len;
        if kind == b"IHDR" {
            after_ihdr = Some(at);
        }
    }
    Ok((
        after_ihdr.ok_or_else(|| anyhow::anyhow!("PNG without IHDR"))?,
        false,
    ))
}

/// Inserts an `eXIf` chunk right after IHDR.
pub fn png_insert_exif(png: &[u8], block: &[u8]) -> anyhow::Result<Vec<u8>> {
    let (at, _) = png_scan(png)?;
    let mut out = Vec::with_capacity(png.len() + block.len() + 12);
    out.extend(&png[..at]);
    out.extend(png_chunk(b"eXIf", block));
    out.extend(&png[at..]);
    Ok(out)
}

/// Rewrites `path` with `insert` spliced in at byte `at`, through a
/// temporary file next to it.
fn splice_file(path: &Path, at: u64, insert: &[u8]) -> anyhow::Result<()> {
    rewrite_file(path, &[(at, 0, insert)])
}

/// Rewrites `path` through a temporary file next to it, applying edits
/// `(offset, bytes removed, bytes inserted)` in ascending offset order.
fn rewrite_file(path: &Path, edits: &[(u64, u64, &[u8])]) -> anyhow::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".exif-{}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let result = (|| -> anyhow::Result<()> {
        let mut src = std::fs::File::open(path)?;
        let mut w = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        let mut pos = 0u64;
        for &(at, remove, insert) in edits {
            anyhow::ensure!(at >= pos, "overlapping edits");
            let copied = std::io::copy(&mut (&mut src).take(at - pos), &mut w)?;
            anyhow::ensure!(copied == at - pos, "file shorter than expected");
            w.write_all(insert)?;
            let skipped = std::io::copy(&mut (&mut src).take(remove), &mut std::io::sink())?;
            anyhow::ensure!(skipped == remove, "file shorter than expected");
            pos = at + remove;
        }
        std::io::copy(&mut src, &mut w)?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        // Our own temporary file only; the output itself is untouched.
        let _ = std::fs::remove_file(&tmp);
    }
    result.with_context(|| format!("embed EXIF into {}", path.display()))
}

/// Appends the EXIF/GPS IFDs and an extended copy of IFD0 to a classic TIFF
/// and repoints the header. Existing IFD0 tags win over the copied ones;
/// strip/tile data and the rest of the IFD chain stay where they are.
fn tiff_append_exif(path: &Path, e: &OutputExif) -> anyhow::Result<bool> {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    let mut hdr = [0u8; 16];
    f.read_exact(&mut hdr[..8])?;
    let (le, big) = match &hdr[..4] {
        b"II*\0" => (true, false),
        b"MM\0*" => (false, false),
        b"II+\0" => (true, true),
        b"MM\0+" => (false, true),
        _ => return Ok(false),
    };
    let rd16 = |b: &[u8]| {
        if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        }
    };
    // A classic 4-byte or BigTIFF 8-byte unsigned word.
    let rdw = |b: &[u8]| -> u64 {
        let n = if big { 8 } else { 4 };
        let mut a = [0u8; 8];
        if le {
            a[..n].copy_from_slice(&b[..n]);
            u64::from_le_bytes(a)
        } else {
            a[8 - n..].copy_from_slice(&b[..n]);
            u64::from_be_bytes(a)
        }
    };
    let ifd0_ptr_at = if big {
        f.read_exact(&mut hdr[8..16])?;
        anyhow::ensure!(
            rd16(&hdr[4..6]) == 8,
            "BigTIFF with unsupported offset size"
        );
        8u64
    } else {
        4u64
    };
    let ifd0_at = rdw(&hdr[ifd0_ptr_at as usize..]);
    let (count_len, entry_len, word_len) = if big { (8, 20, 8) } else { (2, 12, 4) };
    f.seek(SeekFrom::Start(ifd0_at))?;
    let mut nb = [0u8; 8];
    f.read_exact(&mut nb[..count_len])?;
    let n = if big {
        rdw(&nb) as usize
    } else {
        rd16(&nb) as usize
    };
    anyhow::ensure!(n < 4096, "implausible IFD0 entry count {n}");
    let mut raw = vec![0u8; entry_len * n + word_len];
    f.read_exact(&mut raw)?;
    let next = rdw(&raw[entry_len * n..]);
    let existing: Vec<(u16, Vec<u8>)> = (0..n)
        .map(|i| {
            let e = raw[entry_len * i..entry_len * (i + 1)].to_vec();
            (rd16(&e), e)
        })
        .collect();
    if existing.iter().any(|(t, _)| *t == TAG_EXIF_IFD) {
        return Ok(false);
    }

    let end = f.seek(SeekFrom::End(0))?;
    let mut base = end + (end % 2);
    if !big {
        anyhow::ensure!(
            base < u64::from(u32::MAX) - 1_000_000,
            "TIFF too large for 32-bit EXIF offsets"
        );
    }
    let mut blob: Vec<u8> = vec![0; (base - end) as usize];
    let pointer = |at: u64| {
        if big {
            Value::Long8(at)
        } else {
            Value::Long(at as u32)
        }
    };

    let exif_bytes = write_ifd_any(&mut exif_entries(e), base, 0, le, big);
    let exif_at = base;
    base += exif_bytes.len() as u64;
    blob.extend(&exif_bytes);
    let gps_at = if let Some(gps) = &e.gps {
        let at = base;
        let bytes = write_ifd_any(&mut gps_entries(gps), at, 0, le, big);
        base += bytes.len() as u64;
        blob.extend(bytes);
        Some(at)
    } else {
        None
    };

    // New IFD0: existing entries verbatim (their offsets stay valid) plus
    // the tags they lack. Values of the added tags go after the new IFD.
    let mut added: Vec<(u16, Value)> = ifd0_entries(e)
        .into_iter()
        .filter(|(t, _)| !existing.iter().any(|(et, _)| et == t))
        .collect();
    added.push((TAG_EXIF_IFD, pointer(exif_at)));
    if let Some(at) = gps_at {
        added.push((TAG_GPS_IFD, pointer(at)));
    }
    let new_ifd_at = base;
    let total = existing.len() + added.len();
    let head_len = count_len + entry_len * total + word_len;
    let u16b = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
    let word = |v: u64| -> Vec<u8> {
        match (big, le) {
            (true, true) => v.to_le_bytes().to_vec(),
            (true, false) => v.to_be_bytes().to_vec(),
            (false, true) => (v as u32).to_le_bytes().to_vec(),
            (false, false) => (v as u32).to_be_bytes().to_vec(),
        }
    };
    let mut rows: Vec<(u16, Vec<u8>)> = existing.clone();
    let mut data: Vec<u8> = Vec::new();
    for (tag, value) in &added {
        let (typ, count) = value.type_and_count();
        let bytes = value.bytes(le);
        let mut row = Vec::with_capacity(entry_len);
        row.extend(u16b(*tag));
        row.extend(u16b(typ));
        row.extend(word(u64::from(count)));
        if bytes.len() <= word_len {
            let mut inline = bytes;
            inline.resize(word_len, 0);
            row.extend(inline);
        } else {
            let at = new_ifd_at + head_len as u64 + data.len() as u64;
            row.extend(word(at));
            data.extend(&bytes);
            if data.len() % 2 == 1 {
                data.push(0);
            }
        }
        rows.push((*tag, row));
    }
    rows.sort_by_key(|(t, _)| *t);
    if big {
        blob.extend(word(total as u64));
    } else {
        blob.extend(u16b(total as u16));
    }
    for (_, row) in &rows {
        blob.extend(row);
    }
    blob.extend(word(next));
    blob.extend(data);

    f.seek(SeekFrom::Start(end))?;
    f.write_all(&blob)?;
    f.seek(SeekFrom::Start(ifd0_ptr_at))?;
    f.write_all(&word(new_ifd_at))?;
    f.sync_all()?;
    Ok(true)
}

/// Embeds `e` into a finished JPEG, PNG or classic TIFF file in place.
/// Returns `false` when the format is not supported, the file already
/// carries EXIF, or there is nothing to write.
pub fn embed_exif_in_file(path: &Path, e: &OutputExif) -> anyhow::Result<bool> {
    if e.is_empty() {
        return Ok(false);
    }
    let mut head = vec![0u8; 1 << 16];
    let got = std::fs::File::open(path)
        .with_context(|| format!("open {}", path.display()))?
        .read(&mut head)?;
    head.truncate(got);
    if head.starts_with(&[0xFF, 0xD8]) {
        if jpeg_has_exif(&head) {
            return Ok(false);
        }
        let block = exif_tiff_block(e);
        if block.len() > JPEG_EXIF_MAX {
            return Ok(false);
        }
        let at = jpeg_exif_insert_at(&head)?;
        splice_file(path, at as u64, &jpeg_app1_segment(&block))?;
        return Ok(true);
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        let (at, has) = png_scan(&head)?;
        if has {
            return Ok(false);
        }
        splice_file(path, at as u64, &png_chunk(b"eXIf", &exif_tiff_block(e)))?;
        return Ok(true);
    }
    if head.starts_with(b"II*\0")
        || head.starts_with(b"MM\0*")
        || head.starts_with(b"II+\0")
        || head.starts_with(b"MM\0+")
    {
        return tiff_append_exif(path, e);
    }
    if head.starts_with(b"8BPS") {
        return psd_insert_exif(path, e);
    }
    if head.starts_with(&JXL_CODESTREAM) || head.starts_with(&JXL_SIGNATURE_BOX) {
        return jxl_insert_exif(path, &head, e);
    }
    if head.starts_with(&JP2_SIGNATURE_BOX) {
        return jp2_insert_exif(path, &head, e);
    }
    Ok(false)
}

/// Bare JPEG XL codestream signature.
const JXL_CODESTREAM: [u8; 2] = [0xFF, 0x0A];
/// JPEG XL container signature box.
const JXL_SIGNATURE_BOX: [u8; 12] = [
    0, 0, 0, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
];
/// JPEG 2000 (JP2) signature box.
const JP2_SIGNATURE_BOX: [u8; 12] = [
    0, 0, 0, 0x0C, b'j', b'P', b' ', b' ', 0x0D, 0x0A, 0x87, 0x0A,
];
/// `uuid` of the EXIF box in JP2 files (the form ExifTool writes: the TIFF
/// structure follows the UUID directly).
pub const JP2_EXIF_UUID: [u8; 16] = *b"JpgTiffExif->JP2";

fn isobmff_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut b = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
    b.extend(kind);
    b.extend(payload);
    b
}

/// Top-level boxes of an ISOBMFF-style file prefix: `(type, start, end)`;
/// `end` is `None` for a box that runs to the end of the file or beyond
/// the prefix.
fn top_level_boxes(head: &[u8]) -> Vec<([u8; 4], usize, Option<u64>)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + 8 <= head.len() {
        let len32 = u32::from_be_bytes(head[at..at + 4].try_into().unwrap_or_default());
        let kind: [u8; 4] = head[at + 4..at + 8].try_into().unwrap_or_default();
        let len = match len32 {
            0 => None,
            1 => head
                .get(at + 8..at + 16)
                .map(|b| u64::from_be_bytes(b.try_into().unwrap_or_default())),
            n => Some(u64::from(n)),
        };
        let end = len.map(|l| at as u64 + l);
        out.push((kind, at, end));
        match end {
            Some(e) if e > at as u64 + 8 && e <= head.len() as u64 => at = e as usize,
            _ => break,
        }
    }
    out
}

/// EXIF for JPEG XL: an `Exif` box (4-byte TIFF header offset, then the TIFF
/// structure). A container gains the box after `ftyp`; a bare codestream is
/// wrapped into the container form (signature, `ftyp`, `Exif`, `jxlc`), the
/// codestream bytes unchanged.
fn jxl_insert_exif(path: &Path, head: &[u8], e: &OutputExif) -> anyhow::Result<bool> {
    let mut payload = 0u32.to_be_bytes().to_vec();
    payload.extend(exif_tiff_block(e));
    let exif_box = isobmff_box(b"Exif", &payload);
    if head.starts_with(&JXL_CODESTREAM) {
        let len = std::fs::metadata(path)?.len();
        let mut prefix = JXL_SIGNATURE_BOX.to_vec();
        prefix.extend(isobmff_box(b"ftyp", b"jxl \0\0\0\0jxl "));
        prefix.extend(&exif_box);
        // jxlc: 64-bit size form when the codestream needs it.
        if len + 8 <= u64::from(u32::MAX) {
            prefix.extend(((len + 8) as u32).to_be_bytes());
            prefix.extend(b"jxlc");
        } else {
            prefix.extend(1u32.to_be_bytes());
            prefix.extend(b"jxlc");
            prefix.extend((len + 16).to_be_bytes());
        }
        rewrite_file(path, &[(0, 0, &prefix)])?;
        return Ok(true);
    }
    let boxes = top_level_boxes(head);
    if boxes.iter().any(|(k, _, _)| k == b"Exif") {
        return Ok(false);
    }
    let Some(&(_, _, Some(after_ftyp))) = boxes.iter().find(|(k, _, _)| k == b"ftyp") else {
        anyhow::bail!("JPEG XL container without ftyp box");
    };
    rewrite_file(path, &[(after_ftyp, 0, &exif_box)])?;
    Ok(true)
}

/// EXIF for JPEG 2000: a `uuid` box ([`JP2_EXIF_UUID`] + TIFF structure)
/// after the `jp2h` header box, next to the XMP `uuid` box.
fn jp2_insert_exif(path: &Path, head: &[u8], e: &OutputExif) -> anyhow::Result<bool> {
    let boxes = top_level_boxes(head);
    let has_exif = boxes.iter().any(|&(k, start, _)| {
        &k == b"uuid" && head.get(start + 8..start + 24) == Some(&JP2_EXIF_UUID[..])
    });
    if has_exif {
        return Ok(false);
    }
    let Some(&(_, _, Some(after_jp2h))) = boxes.iter().find(|(k, _, _)| k == b"jp2h") else {
        anyhow::bail!("JP2 file without a jp2h header box");
    };
    let mut payload = JP2_EXIF_UUID.to_vec();
    payload.extend(exif_tiff_block(e));
    rewrite_file(path, &[(after_jp2h, 0, &isobmff_box(b"uuid", &payload))])?;
    Ok(true)
}

/// Photoshop image resource holding an EXIF (TIFF-structured) block.
const PSD_EXIF_RESOURCE: u16 = 1058;

/// Adds the EXIF block as image resource 1058 to a PSD/PSB file (the
/// layout Photoshop writes): the block is appended to the image resources
/// section and the section length updated; pixel data and layers move
/// unchanged. Files that already carry resource 1058 are left alone.
fn psd_insert_exif(path: &Path, e: &OutputExif) -> anyhow::Result<bool> {
    let mut f = std::fs::File::open(path)?;
    let mut hdr = [0u8; 30];
    f.read_exact(&mut hdr)?;
    let color_mode_len = u64::from(u32::from_be_bytes(hdr[26..30].try_into()?));
    let res_at = 30 + color_mode_len;
    f.seek(SeekFrom::Start(res_at))?;
    let mut len = [0u8; 4];
    f.read_exact(&mut len)?;
    let res_len = u32::from_be_bytes(len);
    let mut res = vec![0u8; res_len as usize];
    f.read_exact(&mut res)?;
    drop(f);
    // Walk the existing blocks: 8BIM, id, Pascal name (even-padded), u32
    // size, data (even-padded).
    let mut i = 0usize;
    while i + 12 <= res.len() {
        anyhow::ensure!(&res[i..i + 4] == b"8BIM", "psd: malformed image resources");
        let id = u16::from_be_bytes([res[i + 4], res[i + 5]]);
        if id == PSD_EXIF_RESOURCE {
            return Ok(false);
        }
        let name_len = 1 + usize::from(res[i + 6]);
        let name_len = name_len + name_len % 2;
        let size_at = i + 6 + name_len;
        anyhow::ensure!(size_at + 4 <= res.len(), "psd: malformed image resources");
        let size = u32::from_be_bytes(res[size_at..size_at + 4].try_into()?) as usize;
        i = size_at + 4 + size + size % 2;
    }
    let data = exif_tiff_block(e);
    let mut block = b"8BIM".to_vec();
    block.extend(PSD_EXIF_RESOURCE.to_be_bytes());
    block.extend([0, 0]);
    block.extend((data.len() as u32).to_be_bytes());
    block.extend(&data);
    if data.len() % 2 == 1 {
        block.push(0);
    }
    let new_len = u32::try_from(u64::from(res_len) + block.len() as u64)?.to_be_bytes();
    let end = res_at + 4 + u64::from(res_len);
    rewrite_file(path, &[(res_at, 4, &new_len), (end, 0, &block)])?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> OutputExif {
        OutputExif {
            make: Some("Canon".into()),
            model: Some("Canon EOS 40D".into()),
            software: "AuraStitch 1.0".into(),
            date_time_original: Some("2011:04:22 06:58:14".into()),
            offset_time_original: Some("+02:00".into()),
            f_number: Some(10.0),
            iso: Some(100),
            gps: Some(GpsMetadata {
                lat_deg: 46.25,
                lon_deg: -13.5,
                alt_m: Some(312.5),
            }),
            resolution_ppi: None,
        }
    }

    /// Minimal reader: (tag -> (type, count, value bytes)) for IFD0 and the
    /// IFDs it points to.
    type Ifd = std::collections::BTreeMap<u16, (u16, u32, Vec<u8>)>;

    fn read_ifds(t: &[u8]) -> Vec<Ifd> {
        let le = &t[..2] == b"II";
        let r16 = |b: &[u8]| {
            if le {
                u16::from_le_bytes([b[0], b[1]])
            } else {
                u16::from_be_bytes([b[0], b[1]])
            }
        };
        let r32 = |b: &[u8]| {
            let a = [b[0], b[1], b[2], b[3]];
            if le {
                u32::from_le_bytes(a)
            } else {
                u32::from_be_bytes(a)
            }
        };
        let size = |typ: u16| match typ {
            3 => 2,
            4 | 9 => 4,
            5 | 10 => 8,
            _ => 1,
        };
        let read = |at: usize| {
            let n = r16(&t[at..]) as usize;
            (0..n)
                .map(|i| {
                    let e = &t[at + 2 + 12 * i..at + 14 + 12 * i];
                    let (tag, typ, cnt) = (r16(e), r16(&e[2..]), r32(&e[4..]));
                    let len = size(typ) * cnt as usize;
                    let val = if len <= 4 {
                        e[8..8 + len].to_vec()
                    } else {
                        let o = r32(&e[8..]) as usize;
                        t[o..o + len].to_vec()
                    };
                    (tag, (typ, cnt, val))
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let ifd0 = read(r32(&t[4..]) as usize);
        let mut out = vec![ifd0.clone()];
        for tag in [TAG_EXIF_IFD, TAG_GPS_IFD] {
            if let Some((_, _, v)) = ifd0.get(&tag) {
                out.push(read(r32(v) as usize));
            }
        }
        out
    }

    #[test]
    fn dates_convert_from_iso_8601() {
        assert_eq!(
            exif_date_time("2011-04-22T06:58:14"),
            Some(("2011:04:22 06:58:14".into(), None))
        );
        assert_eq!(
            exif_date_time("2024-01-02T03:04:05.123+01:00"),
            Some(("2024:01:02 03:04:05".into(), Some("+01:00".into())))
        );
        assert_eq!(
            exif_date_time("2024-01-02T03:04:05Z").unwrap().1.as_deref(),
            Some("+00:00")
        );
        assert_eq!(exif_date_time("2024-01-02"), None);
        assert_eq!(exif_date_time("not a date at all!!"), None);
    }

    #[test]
    fn block_carries_camera_tags_and_gps() {
        let block = exif_tiff_block(&sample());
        let ifds = read_ifds(&block);
        assert_eq!(ifds.len(), 3);
        let (ifd0, exif, gps) = (&ifds[0], &ifds[1], &ifds[2]);
        assert_eq!(ifd0[&0x010f].2, b"Canon\0");
        assert_eq!(ifd0[&0x0110].2, b"Canon EOS 40D\0");
        assert_eq!(ifd0[&0x0131].2, b"AuraStitch 1.0\0");
        assert_eq!(ifd0[&0x011a].2, [0x30, 0x75, 0, 0, 100, 0, 0, 0]); // 30000/100
        assert_eq!(exif[&0x829d].2, [100, 0, 0, 0, 10, 0, 0, 0]); // f/10
        assert_eq!(exif[&0x8827].2, [100, 0]);
        assert_eq!(exif[&0x9000].2, b"0230");
        assert_eq!(exif[&0x9003].2, b"2011:04:22 06:58:14\0");
        assert_eq!(exif[&0x9004].2, b"2011:04:22 06:58:14\0");
        assert_eq!(exif[&0x9011].2, b"+02:00\0");
        assert_eq!(gps[&0x0001].2, b"N\0");
        assert_eq!(gps[&0x0003].2, b"W\0");
        // 13.5 deg = 13 deg 30 min 0 s
        assert_eq!(
            &gps[&0x0004].2[..16],
            &[13, 0, 0, 0, 1, 0, 0, 0, 30, 0, 0, 0, 1, 0, 0, 0]
        );
        assert_eq!(gps[&0x0005].2, [0]);
        // Tags sorted ascending in every IFD (TIFF requirement).
        for ifd in &ifds {
            let tags: Vec<_> = ifd.keys().collect();
            assert!(tags.windows(2).all(|w| w[0] < w[1]));
        }
    }

    #[test]
    fn jpeg_png_and_tiff_files_gain_exif_and_keep_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let img =
            image::RgbImage::from_fn(37, 23, |x, y| image::Rgb([x as u8 * 6, y as u8 * 9, 99]));
        let e = sample();
        for name in ["a.jpg", "a.png", "a.tif"] {
            let p = dir.path().join(name);
            img.save(&p).unwrap();
            let before = image::open(&p).unwrap().to_rgb8();
            assert!(embed_exif_in_file(&p, &e).unwrap(), "{name}");
            // Second call is a no-op: the file already carries EXIF.
            assert!(!embed_exif_in_file(&p, &e).unwrap(), "{name} twice");
            let after = image::open(&p).unwrap().to_rgb8();
            assert_eq!(before, after, "{name} pixels");
            let bytes = std::fs::read(&p).unwrap();
            let tiff: Vec<u8> = if name.ends_with("jpg") {
                let at = bytes.windows(6).position(|w| w == b"Exif\0\0").unwrap() + 6;
                bytes[at..].to_vec()
            } else if name.ends_with("png") {
                let at = bytes.windows(4).position(|w| w == b"eXIf").unwrap();
                let len = u32::from_be_bytes(bytes[at - 4..at].try_into().unwrap()) as usize;
                assert!(at < bytes.windows(4).position(|w| w == b"IDAT").unwrap());
                bytes[at + 4..at + 4 + len].to_vec()
            } else {
                bytes.clone()
            };
            let ifds = read_ifds(&tiff);
            assert_eq!(ifds[0][&0x010f].2, b"Canon\0", "{name}");
            assert_eq!(ifds[1][&0x9003].2, b"2011:04:22 06:58:14\0", "{name}");
            assert_eq!(ifds[2][&0x0002].1, 3, "{name}");
        }
        // The image crate's own decoder reads the EXIF back from all three.
        for name in ["a.jpg", "a.png", "a.tif"] {
            let p = dir.path().join(name);
            let mut dec = image::ImageReader::open(&p)
                .unwrap()
                .with_guessed_format()
                .unwrap()
                .into_decoder()
                .unwrap();
            use image::ImageDecoder as _;
            if name != "a.tif" {
                let raw = dec.exif_metadata().unwrap().expect(name);
                assert!(raw.starts_with(b"II*\0"), "{name}");
            }
        }
    }

    #[test]
    fn nothing_to_write_leaves_the_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.png");
        image::RgbImage::new(4, 4).save(&p).unwrap();
        let before = std::fs::read(&p).unwrap();
        let e = OutputExif {
            software: "AuraStitch".into(),
            ..Default::default()
        };
        assert!(!embed_exif_in_file(&p, &e).unwrap());
        assert_eq!(std::fs::read(&p).unwrap(), before);
    }

    #[test]
    fn psd_gets_exif_resource_and_keeps_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.psd");
        let rgba: Vec<u8> = (0..4 * 5 * 3).map(|v| (v * 7) as u8).collect();
        crate::export::formats::psd::write_rgba8_psd_with_icc_and_xmp(
            &path,
            5,
            3,
            &rgba,
            Some(b"icc-odd"),
            None,
            crate::export::formats::psd::PsdVersion::Psd,
        )
        .unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(embed_exif_in_file(&path, &sample()).unwrap());
        assert!(!embed_exif_in_file(&path, &sample()).unwrap(), "idempotent");
        let after = std::fs::read(&path).unwrap();
        let cm = u32::from_be_bytes(after[26..30].try_into().unwrap()) as usize;
        let res_at = 30 + cm;
        let old_len = u32::from_be_bytes(before[res_at..res_at + 4].try_into().unwrap()) as usize;
        let new_len = u32::from_be_bytes(after[res_at..res_at + 4].try_into().unwrap()) as usize;
        let block = exif_tiff_block(&sample());
        assert_eq!(new_len, old_len + 12 + block.len() + block.len() % 2);
        // Old resources unchanged, EXIF block appended, rest of file intact.
        assert_eq!(
            after[res_at + 4..res_at + 4 + old_len],
            before[res_at + 4..res_at + 4 + old_len]
        );
        let b = res_at + 4 + old_len;
        assert_eq!(&after[b..b + 6], b"8BIM\x04\x22");
        assert_eq!(after[b + 12..b + 12 + block.len()], block[..]);
        assert_eq!(
            after[res_at + 4 + new_len..],
            before[res_at + 4 + old_len..]
        );
    }

    /// The TIFF structure inside an EXIF payload parses with kamadak-exif
    /// and carries the camera.
    fn assert_exif_payload(tiff: &[u8]) {
        let exif = ::exif::Reader::new()
            .read_raw(tiff.to_vec())
            .expect("EXIF parses");
        let make = exif
            .get_field(::exif::Tag::Make, ::exif::In::PRIMARY)
            .expect("Make")
            .display_value()
            .to_string();
        assert!(make.contains("Canon"), "{make}");
        assert!(exif
            .get_field(::exif::Tag::FNumber, ::exif::In::PRIMARY)
            .is_some());
        assert!(exif
            .get_field(::exif::Tag::GPSLatitude, ::exif::In::PRIMARY)
            .is_some());
    }

    fn boxes(bytes: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
        let mut out = Vec::new();
        let mut at = 0;
        while at + 8 <= bytes.len() {
            let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            let kind: [u8; 4] = bytes[at + 4..at + 8].try_into().unwrap();
            let (head, len) = if len == 1 {
                (
                    16,
                    u64::from_be_bytes(bytes[at + 8..at + 16].try_into().unwrap()) as usize,
                )
            } else if len == 0 {
                (8, bytes.len() - at)
            } else {
                (8, len)
            };
            out.push((kind, bytes[at + head..at + len].to_vec()));
            at += len;
        }
        out
    }

    #[test]
    fn bigtiff_gains_exif_and_keeps_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.tif");
        let rgba: Vec<u8> = (0..4 * 9 * 7).map(|v| (v * 5) as u8).collect();
        let opts = crate::export::options::TiffOptions {
            bigtiff: crate::export::options::BigTiffMode::On,
            ..Default::default()
        };
        crate::export::formats::tiff::write_rgba8_tiff_with_options(&path, 9, 7, &rgba, opts)
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        assert_eq!(&before[..4], b"II+\0", "BigTIFF written");
        let pixels_before = crate::input::load_image(&path).unwrap().to_rgba8();
        assert!(embed_exif_in_file(&path, &sample()).unwrap());
        assert!(!embed_exif_in_file(&path, &sample()).unwrap(), "idempotent");
        let after = std::fs::read(&path).unwrap();
        assert_eq!(
            after[..before.len()][16..],
            before[16..],
            "original bytes kept"
        );
        assert_eq!(
            crate::input::load_image(&path).unwrap().to_rgba8(),
            pixels_before
        );
        // IFD0 -> EXIF IFD (LONG8 pointer) -> FNumber.
        let u64at = |o: usize| u64::from_le_bytes(after[o..o + 8].try_into().unwrap()) as usize;
        let u16at = |o: usize| u16::from_le_bytes(after[o..o + 2].try_into().unwrap());
        let ifd0 = u64at(8);
        let entries = |ifd: usize| -> Vec<(u16, u16, usize)> {
            (0..u64at(ifd))
                .map(|k| {
                    let e = ifd + 8 + 20 * k;
                    (u16at(e), u16at(e + 2), e + 12)
                })
                .collect()
        };
        let ifd0_entries = entries(ifd0);
        let tags: Vec<u16> = ifd0_entries.iter().map(|e| e.0).collect();
        assert!(tags.windows(2).all(|w| w[0] < w[1]), "sorted tags");
        assert!(tags.contains(&0x010F) && tags.contains(&0x8825));
        let &(_, typ, value_at) = ifd0_entries.iter().find(|e| e.0 == TAG_EXIF_IFD).unwrap();
        assert_eq!(typ, 16, "LONG8 pointer");
        let exif_tags: Vec<u16> = entries(u64at(value_at)).iter().map(|e| e.0).collect();
        assert!(
            exif_tags.contains(&0x829D) && exif_tags.contains(&0x9003),
            "{exif_tags:x?}"
        );
    }

    #[test]
    fn jp2_gains_an_exif_uuid_box_and_keeps_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.jp2");
        let rgb: Vec<u8> = (0..3 * 16 * 12).map(|v| (v * 3) as u8).collect();
        crate::export::formats::jp2::write_rgb8_jp2(&path, 16, 12, &rgb).unwrap();
        let pixels_before = crate::input::load_image(&path).unwrap().to_rgb8();
        assert!(embed_exif_in_file(&path, &sample()).unwrap());
        assert!(!embed_exif_in_file(&path, &sample()).unwrap(), "idempotent");
        assert_eq!(
            crate::input::load_image(&path).unwrap().to_rgb8(),
            pixels_before
        );
        let b = boxes(&std::fs::read(&path).unwrap());
        let kinds: Vec<&[u8; 4]> = b.iter().map(|(k, _)| k).collect();
        let jp2h = kinds.iter().position(|k| *k == b"jp2h").unwrap();
        assert_eq!(kinds[jp2h + 1], b"uuid", "EXIF follows the header box");
        let payload = &b[jp2h + 1].1;
        assert_eq!(payload[..16], JP2_EXIF_UUID);
        assert_exif_payload(&payload[16..]);
        assert!(kinds.contains(&b"jp2c"));
    }

    #[test]
    fn bare_jxl_codestream_is_wrapped_with_an_exif_box() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.jxl");
        let codestream: Vec<u8> = [0xFF, 0x0A]
            .into_iter()
            .chain((0..999).map(|v| v as u8))
            .collect();
        std::fs::write(&path, &codestream).unwrap();
        assert!(embed_exif_in_file(&path, &sample()).unwrap());
        assert!(!embed_exif_in_file(&path, &sample()).unwrap(), "idempotent");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes[..12], JXL_SIGNATURE_BOX);
        let b = boxes(&bytes);
        let kinds: Vec<[u8; 4]> = b.iter().map(|(k, _)| *k).collect();
        assert_eq!(kinds, vec![*b"JXL ", *b"ftyp", *b"Exif", *b"jxlc"]);
        assert_eq!(b[1].1, b"jxl \0\0\0\0jxl ");
        assert_eq!(b[2].1[..4], [0, 0, 0, 0], "TIFF header offset");
        assert_exif_payload(&b[2].1[4..]);
        assert_eq!(b[3].1, codestream, "codestream unchanged");
    }

    #[cfg(feature = "jxl-encode")]
    #[test]
    fn encoded_jxl_keeps_decoding_after_exif() {
        let dir = tempfile::tempdir().unwrap();
        for xmp in [None, Some("<x:xmpmeta xmlns:x='adobe:ns:meta/'/>")] {
            let path = dir.path().join(format!("e{}.jxl", xmp.is_some()));
            let rgb: Vec<u8> = (0..3 * 16 * 12).map(|v| (v * 7) as u8).collect();
            match xmp {
                None => crate::export::formats::jxl::write_rgb8_jxl(&path, 16, 12, &rgb).unwrap(),
                Some(x) => crate::export::formats::jxl::write_rgb8_jxl_with_color_and_xmp(
                    &path,
                    16,
                    12,
                    &rgb,
                    crate::export::formats::jxl::JxlColorSpec::Srgb,
                    Some(x),
                )
                .unwrap(),
            }
            let before = crate::input::load_image(&path).unwrap().to_rgb8();
            assert!(embed_exif_in_file(&path, &sample()).unwrap());
            assert_eq!(crate::input::load_image(&path).unwrap().to_rgb8(), before);
            let b = boxes(&std::fs::read(&path).unwrap());
            let exif = b.iter().find(|(k, _)| k == b"Exif").expect("Exif box");
            assert_exif_payload(&exif.1[4..]);
        }
    }
}
