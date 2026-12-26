//! Minimal TIFF directory tree for the DNG decoder.
//!
//! Reads the IFD0 chain (at most 100 directories) and, recursively up to
//! depth 10, the directories behind `SubIFDs` (330) and `ExifIFD` (34665).
//! Lookups search a directory's own entries first, then its children
//! depth-first, in file order; a tag repeated within one directory keeps its
//! last entry. Unparsable child directories are skipped. Every directory
//! offset is read once and at most [`MAX_DIRECTORIES`] are tried, so a file
//! whose directories point back at each other cannot expand without end.

use std::collections::{HashMap, HashSet};

/// Directory offsets tried per file (real DNGs have fewer than twenty).
const MAX_DIRECTORIES: usize = 1000;

pub(crate) mod tag {
    pub const NEW_SUBFILE_TYPE: u16 = 254;
    pub const IMAGE_WIDTH: u16 = 256;
    pub const IMAGE_LENGTH: u16 = 257;
    pub const BITS_PER_SAMPLE: u16 = 258;
    pub const COMPRESSION: u16 = 259;
    pub const PHOTOMETRIC: u16 = 262;
    pub const MAKE: u16 = 271;
    pub const MODEL: u16 = 272;
    pub const STRIP_OFFSETS: u16 = 273;
    pub const ORIENTATION: u16 = 274;
    pub const SAMPLES_PER_PIXEL: u16 = 277;
    pub const ROWS_PER_STRIP: u16 = 278;
    pub const STRIP_BYTE_COUNTS: u16 = 279;
    pub const TILE_WIDTH: u16 = 322;
    pub const TILE_LENGTH: u16 = 323;
    pub const TILE_OFFSETS: u16 = 324;
    pub const TILE_BYTE_COUNTS: u16 = 325;
    pub const SUB_IFDS: u16 = 330;
    pub const CFA_REPEAT_PATTERN_DIM: u16 = 33421;
    pub const CFA_PATTERN: u16 = 33422;
    pub const EXIF_IFD: u16 = 34665;
    pub const DNG_VERSION: u16 = 50706;
    pub const LINEARIZATION_TABLE: u16 = 50712;
    pub const BLACK_LEVEL: u16 = 50714;
    pub const WHITE_LEVEL: u16 = 50717;
    pub const COLOR_MATRIX_1: u16 = 50721;
    pub const COLOR_MATRIX_2: u16 = 50722;
    pub const AS_SHOT_NEUTRAL: u16 = 50728;
    pub const ACTIVE_AREA: u16 = 50829;
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Entry {
    typ: u16,
    count: usize,
    offset: usize,
    little: bool,
}

/// Bytes per value for TIFF types 1..=13 (0 = unknown, read as bytes).
fn type_size(typ: u16) -> usize {
    match typ {
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 => 8,
        _ => 1,
    }
}

impl Entry {
    pub(crate) fn count(&self) -> usize {
        self.count
    }

    fn u16_at(&self, buf: &[u8], at: usize) -> Option<u16> {
        let b = buf.get(at..at + 2)?;
        Some(if self.little {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    }

    fn u32_at(&self, buf: &[u8], at: usize) -> Option<u32> {
        let b = buf.get(at..at + 4)?;
        let b = [b[0], b[1], b[2], b[3]];
        Some(if self.little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }

    /// Integer value `idx` (BYTE, SHORT, SSHORT, LONG, UNDEFINED as LONG,
    /// SLONG, IFD); `None` for other types or out of range.
    pub(crate) fn u32(&self, buf: &[u8], idx: usize) -> Option<u32> {
        if idx >= self.count {
            return None;
        }
        match self.typ {
            1 => buf.get(self.offset + idx).map(|&b| u32::from(b)),
            3 | 8 => self.u16_at(buf, self.offset + 2 * idx).map(u32::from),
            4 | 7 | 9 | 13 => self.u32_at(buf, self.offset + 4 * idx),
            _ => None,
        }
    }

    /// Numeric value `idx` as f32: RATIONAL and SRATIONAL as `num / den`,
    /// integers as by [`Self::u32`].
    pub(crate) fn f32(&self, buf: &[u8], idx: usize) -> Option<f32> {
        if idx >= self.count {
            return None;
        }
        match self.typ {
            5 => {
                let a = self.u32_at(buf, self.offset + 8 * idx)? as f32;
                let b = self.u32_at(buf, self.offset + 8 * idx + 4)? as f32;
                Some(a / b)
            }
            10 => {
                let a = self.u32_at(buf, self.offset + 8 * idx)? as i32 as f32;
                let b = self.u32_at(buf, self.offset + 8 * idx + 4)? as i32 as f32;
                Some(a / b)
            }
            _ => self.u32(buf, idx).map(|v| v as f32),
        }
    }

    /// ASCII value up to the first NUL, trimmed; `None` if not UTF-8.
    pub(crate) fn str<'a>(&self, buf: &'a [u8]) -> Option<&'a str> {
        let data = buf.get(self.offset..self.offset + self.count * type_size(self.typ))?;
        let len = data.iter().position(|&b| b == 0).unwrap_or(data.len());
        std::str::from_utf8(&data[..len]).ok().map(str::trim)
    }

    /// Raw value bytes.
    pub(crate) fn bytes<'a>(&self, buf: &'a [u8]) -> Option<&'a [u8]> {
        buf.get(self.offset..self.offset + self.count * type_size(self.typ))
    }
}

#[derive(Debug, Default)]
pub(crate) struct Ifd {
    entries: HashMap<u16, Entry>,
    children: Vec<Ifd>,
}

impl Ifd {
    pub(crate) fn own(&self, tag: u16) -> Option<&Entry> {
        self.entries.get(&tag)
    }

    /// This directory's entry, else the first in its children (depth-first).
    pub(crate) fn find(&self, tag: u16) -> Option<&Entry> {
        self.entries
            .get(&tag)
            .or_else(|| self.children.iter().find_map(|c| c.find(tag)))
    }

    fn collect<'a>(&'a self, out: &mut Vec<&'a Ifd>) {
        out.push(self);
        for c in &self.children {
            c.collect(out);
        }
    }
}

pub(crate) struct Tiff {
    roots: Vec<Ifd>,
}

impl Tiff {
    pub(crate) fn parse(buf: &[u8]) -> Result<Self, String> {
        let little = match buf.get(..4) {
            Some(b"II\x2a\x00") => true,
            Some(b"MM\x00\x2a") => false,
            _ => return Err("not a TIFF file".into()),
        };
        let probe = Entry {
            typ: 4,
            count: 1,
            offset: 0,
            little,
        };
        let mut next = probe.u32_at(buf, 4).ok_or("truncated TIFF header")? as usize;
        let mut roots = Vec::new();
        let mut seen = HashSet::new();
        for _ in 0..100 {
            if !seen.insert(next) {
                break;
            }
            let (ifd, after) = parse_ifd(buf, next, little, 0, &mut seen)?;
            roots.push(ifd);
            next = after;
            if next == 0 {
                break;
            }
        }
        Ok(Self { roots })
    }

    /// First entry for `tag` in the IFD0 chain, searching depth-first.
    pub(crate) fn find(&self, tag: u16) -> Option<&Entry> {
        self.roots.iter().find_map(|r| r.find(tag))
    }

    /// Every directory, depth-first in file order.
    pub(crate) fn directories(&self) -> Vec<&Ifd> {
        let mut out = Vec::new();
        for r in &self.roots {
            r.collect(&mut out);
        }
        out
    }
}

fn parse_ifd(
    buf: &[u8],
    offset: usize,
    little: bool,
    depth: u32,
    seen: &mut HashSet<usize>,
) -> Result<(Ifd, usize), String> {
    let probe = Entry {
        typ: 4,
        count: 1,
        offset: 0,
        little,
    };
    let num = usize::from(probe.u16_at(buf, offset).ok_or("IFD outside the file")?);
    if num > 4000 {
        return Err(format!("too many entries in IFD ({num})"));
    }
    let mut ifd = Ifd::default();
    for i in 0..num {
        let at = offset + 2 + 12 * i;
        let tag = probe.u16_at(buf, at).ok_or("truncated IFD")?;
        let mut typ = probe.u16_at(buf, at + 2).ok_or("truncated IFD")?;
        if typ == 0 || typ > 13 {
            typ = 1;
        }
        let count = probe.u32_at(buf, at + 4).ok_or("truncated IFD")? as usize;
        let size = count
            .checked_mul(type_size(typ))
            .ok_or("IFD entry size overflows")?;
        let data = if size <= 4 {
            at + 8
        } else {
            probe.u32_at(buf, at + 8).ok_or("truncated IFD")? as usize
        };
        if data.checked_add(size).is_none_or(|end| end > buf.len()) {
            // Values past the end of the file: unusable, skipped.
            continue;
        }
        let entry = Entry {
            typ,
            count,
            offset: data,
            little,
        };
        if tag == tag::SUB_IFDS || tag == tag::EXIF_IFD {
            if depth < 10 {
                for k in 0..count {
                    if seen.len() >= MAX_DIRECTORIES {
                        break;
                    }
                    let Some(child) = entry.u32(buf, k).map(|v| v as usize) else {
                        continue;
                    };
                    if !seen.insert(child) {
                        continue;
                    }
                    if let Ok((c, _)) = parse_ifd(buf, child, little, depth + 1, seen) {
                        ifd.children.push(c);
                    }
                }
            }
            continue;
        }
        ifd.entries.insert(tag, entry);
    }
    let next = probe
        .u32_at(buf, offset + 2 + 12 * num)
        .map_or(0, |v| v as usize);
    Ok((ifd, next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_tiff_and_reads_a_little_endian_directory() {
        assert!(Tiff::parse(b"not a tiff").is_err());
        // II*, IFD at 8: one SHORT entry (Orientation = 6), next = 0.
        let mut b = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&274u16.to_le_bytes());
        b.extend_from_slice(&3u16.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&6u16.to_le_bytes());
        b.extend_from_slice(&[0, 0]);
        b.extend_from_slice(&0u32.to_le_bytes());
        let t = Tiff::parse(&b).unwrap();
        assert_eq!(t.find(tag::ORIENTATION).unwrap().u32(&b, 0), Some(6));
        assert!(t.find(tag::MAKE).is_none());
    }

    #[test]
    fn directories_pointing_at_themselves_are_read_once() {
        // IFD at 8 with one SubIFDs entry of 20 pointers, all back to 8;
        // unbounded recursion would visit 20^10 directories.
        let mut b = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&tag::SUB_IFDS.to_le_bytes());
        b.extend_from_slice(&4u16.to_le_bytes());
        b.extend_from_slice(&20u32.to_le_bytes());
        b.extend_from_slice(&26u32.to_le_bytes());
        b.extend_from_slice(&8u32.to_le_bytes()); // next IFD: itself again
        b.extend_from_slice(&8u32.to_le_bytes().repeat(20));
        assert_eq!(Tiff::parse(&b).unwrap().directories().len(), 1);
    }
}
