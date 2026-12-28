//! DNG OpcodeList extraction and mapping into the embedded-lens-profile
//! applier contract.
//!
//! DNG files can carry geometric lens-correction opcodes in the TIFF tags
//! `OpcodeList1` (51008), `OpcodeList2` (51009) and `OpcodeList3` (51022),
//! stored in the IFD holding the raw image (frequently a SubIFD). Phones and
//! the Adobe DNG Converter put `WarpRectilinear` in `OpcodeList3`, which runs
//! on the demosaiced image. Each tag value is an "opcode list":
//! a u32 opcode count followed by that many opcode records. Every record is
//! `[u32 opcodeID][u32 minVersion][u32 flags][u32 payloadByteCount]`
//! followed by the payload bytes; all fields are BIG-endian regardless of the
//! TIFF byte order (the reference reader wraps the stream in a big-endian
//! view while parsing lists).
//!
//! This module implements from the public DNG specification:
//!
//! - a bounds-checked classic-TIFF IFD walker (little- and big-endian;
//!   BigTIFF is not walked) that collects OpcodeList1/2/3 across the whole
//!   IFD chain including SubIFDs;
//! - the opcode-list record framing parser (unknown opcode IDs are skipped
//!   via their self-described payload byte count);
//! - the `WarpRectilinear` (opcode ID 1) payload parser;
//! - the mapping of a `WarpRectilinear` packet into
//!   [`crate::raw::EmbeddedLensProfile::rectilinear_warp`], which the decoder
//!   applies exactly as the spec's destination-to-source map (optical center,
//!   per-plane radial and tangential terms, `k0` scale included).
//!
//! `WarpFisheye` (opcode ID 2) is not mapped yet; the record is parsed and
//! skipped.

use crate::input_guard::{self, slice_at};
use crate::raw::{DngRectilinearWarp, DngWarpPlane, EmbeddedLensProfile};
use std::collections::BTreeSet;
use std::path::Path;

const TAG_OPCODE_LIST1: u16 = 51008;
const TAG_OPCODE_LIST2: u16 = 51009;
const TAG_OPCODE_LIST3: u16 = 51022;
const TAG_SUB_IFDS: u16 = 330;

const TYPE_BYTE: u16 = 1;
const TYPE_LONG: u16 = 4;
const TYPE_UNDEFINED: u16 = 7;
const TYPE_IFD: u16 = 13;
const TYPE_LONG8: u16 = 16;

/// DNG opcode ID for WarpRectilinear (dngOpcode_WarpRectilinear).
const OPCODE_WARP_RECTILINEAR: u32 = 1;
/// DNG opcode ID for GainMap (dngOpcode_GainMap, DNG 1.3 opcode 9).
const OPCODE_GAIN_MAP: u32 = 9;
/// Sanity bound on a gain map's sample count (rows x columns x planes).
const MAX_GAIN_MAP_SAMPLES: usize = 1 << 20;
/// DNG opcode ID for WarpFisheye (dngOpcode_WarpFisheye). Parsed and skipped.
#[cfg(test)]
const OPCODE_WARP_FISHEYE: u32 = 2;

/// Sanity bounds for hostile/corrupt files.
const MAX_IFDS: usize = 16;
const MAX_SUB_IFDS: usize = 8;
const MAX_OPCODE_LIST_BYTES: usize = 16 * 1024 * 1024;
const MAX_OPCODES_PER_LIST: u32 = 64;

/// Sanity range for the `k0` scale term; packets outside it are rejected as
/// corrupt (real lens corrections stay within a few percent of 1).
const K0_RANGE: std::ops::RangeInclusive<f64> = 0.5..=2.0;

/// Extracted DNG `WarpRectilinear` parameters (all f64, big-endian on disk).
#[derive(Debug, Clone, PartialEq)]
pub struct DngWarpRectilinear {
    /// Number of color planes the packet carries coefficients for (1..=3).
    pub planes: usize,
    /// Per-plane radial polynomial coefficients K0..K3. The DNG convention is
    /// the destination-to-source map
    /// `r_src = r_dst * (K0 + K1*r_dst^2 + K2*r_dst^4 + K3*r_dst^6)` with the
    /// radius normalized to 1.0 at the image corner farthest from the
    /// optical center.
    pub rad: Vec<[f64; 4]>,
    /// Per-plane tangential coefficients (kt0, kt1); usually zero.
    pub tangent: Vec<[f64; 2]>,
    /// Optical center in normalized image coordinates (horizontal, vertical).
    pub center: [f64; 2],
}

/// One decoded opcode record (payload excludes the leading byte count).
#[derive(Debug, Clone, PartialEq)]
pub struct DngOpcode {
    pub id: u32,
    pub min_version: u32,
    pub flags: u32,
    pub payload: Vec<u8>,
}

/// Raw OpcodeList1/2/3 tag-value bytes as found in the TIFF IFDs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpcodeLists {
    pub list1: Option<Vec<u8>>,
    pub list2: Option<Vec<u8>>,
    pub list3: Option<Vec<u8>>,
}

/// Walk the TIFF IFD chain (including SubIFDs) of `path` and return the raw
/// bytes of OpcodeList1/2/3 when present. Returns `None` when the file is not
/// a classic TIFF container.
pub fn extract_opcode_lists(path: &Path) -> Option<OpcodeLists> {
    let data = input_guard::read_regular_file(path).ok()?;
    extract_opcode_lists_from_bytes(&data)
}

/// In-memory variant of [`extract_opcode_lists`] for tests and callers that
/// already hold the file bytes.
pub fn extract_opcode_lists_from_bytes(data: &[u8]) -> Option<OpcodeLists> {
    let r = TiffReader::new(data)?;
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(r.u32(4)? as usize);
    let mut visited = BTreeSet::new();
    let mut lists = OpcodeLists::default();
    let mut sub_ifd_budget = MAX_SUB_IFDS;

    while let Some(ifd_offset) = queue.pop_front() {
        if lists.list1.is_some() && lists.list2.is_some() && lists.list3.is_some() {
            break;
        }
        if visited.len() >= MAX_IFDS || !visited.insert(ifd_offset as u32) {
            continue;
        }
        let entry_count = r.u16(ifd_offset)? as usize;
        // The entries and the offset of the next directory; every sum below
        // stays inside this checked range.
        slice_at(data, ifd_offset, 2 + entry_count * 12 + 4)?;
        let entries_end = ifd_offset + 2 + entry_count * 12;
        for i in 0..entry_count {
            let entry = ifd_offset + 2 + i * 12;
            let tag = r.u16(entry)?;
            match tag {
                TAG_OPCODE_LIST1 | TAG_OPCODE_LIST2 | TAG_OPCODE_LIST3 => {
                    let typ = r.u16(entry + 2)?;
                    if typ != TYPE_BYTE && typ != TYPE_UNDEFINED {
                        continue;
                    }
                    let count = r.u32(entry + 4)? as usize;
                    if count == 0 || count > MAX_OPCODE_LIST_BYTES {
                        continue;
                    }
                    let slot = match tag {
                        TAG_OPCODE_LIST1 => &mut lists.list1,
                        TAG_OPCODE_LIST2 => &mut lists.list2,
                        _ => &mut lists.list3,
                    };
                    if slot.is_some() {
                        continue;
                    }
                    let value_bytes = if count <= 4 {
                        data.get(entry + 8..entry + 8 + count)?
                    } else {
                        let value_offset = r.u32(entry + 8)? as usize;
                        slice_at(data, value_offset, count)?
                    };
                    *slot = Some(value_bytes.to_vec());
                }
                TAG_SUB_IFDS => {
                    let typ = r.u16(entry + 2)?;
                    let count = r.u32(entry + 4)? as usize;
                    if !matches!(typ, TYPE_LONG | TYPE_IFD | TYPE_LONG8) {
                        continue;
                    }
                    if count == 0 || count > 16 || sub_ifd_budget == 0 {
                        continue;
                    }
                    if count <= 1 {
                        // Value fits in the entry's value field.
                        if typ == TYPE_LONG8 {
                            if entry + 16 > data.len() {
                                continue;
                            }
                            let off = r.u64(entry + 8)? as usize;
                            if off != 0 {
                                sub_ifd_budget -= 1;
                                queue.push_back(off);
                            }
                        } else {
                            let off = r.u32(entry + 8)? as usize;
                            if off != 0 {
                                sub_ifd_budget -= 1;
                                queue.push_back(off);
                            }
                        }
                    } else {
                        let values_offset = r.u32(entry + 8)? as usize;
                        for k in 0..count {
                            if sub_ifd_budget == 0 {
                                break;
                            }
                            let value_size = if typ == TYPE_LONG8 { 8 } else { 4 };
                            let at = values_offset + k * value_size;
                            let off = if typ == TYPE_LONG8 {
                                r.u64(at)? as usize
                            } else {
                                r.u32(at)? as usize
                            };
                            if off != 0 {
                                sub_ifd_budget -= 1;
                                queue.push_back(off);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let next_ifd = r.u32(entries_end)? as usize;
        if next_ifd != 0 {
            queue.push_back(next_ifd);
        }
    }

    Some(lists)
}

/// Parse an opcode list (the raw tag value bytes) into opcode records.
/// Unknown opcode IDs are returned as opaque records; callers skip what they
/// do not implement. Returns `None` on malformed framing.
pub fn parse_opcode_list(bytes: &[u8]) -> Option<Vec<DngOpcode>> {
    let mut r = BigEndianReader::new(bytes);
    let count = r.u32()?;
    if count > MAX_OPCODES_PER_LIST {
        return None;
    }
    let mut out = Vec::new();
    for _ in 0..count {
        let id = r.u32()?;
        let min_version = r.u32()?;
        let flags = r.u32()?;
        let payload_len = r.u32()? as usize;
        if payload_len > MAX_OPCODE_LIST_BYTES {
            return None;
        }
        let payload = r.take(payload_len)?.to_vec();
        out.push(DngOpcode {
            id,
            min_version,
            flags,
            payload,
        });
    }
    Some(out)
}

/// Parse a `WarpRectilinear` payload (the bytes after the record's
/// payload-byte-count field): `[u32 planes]`, then per plane 4x f64 radial +
/// 2x f64 tangential coefficients, then 2x f64 center (horizontal,
/// vertical). The record's byte count must equal `4 + 48*planes + 16`.
pub fn parse_warp_rectilinear_payload(payload: &[u8]) -> Option<DngWarpRectilinear> {
    let mut r = BigEndianReader::new(payload);
    let planes = r.u32()? as usize;
    if planes == 0 || planes > 3 || payload.len() != 4 + 48 * planes + 16 {
        return None;
    }
    let mut rad = Vec::with_capacity(planes);
    let mut tangent = Vec::with_capacity(planes);
    for _ in 0..planes {
        rad.push([r.f64()?, r.f64()?, r.f64()?, r.f64()?]);
        tangent.push([r.f64()?, r.f64()?]);
    }
    let center = [r.f64()?, r.f64()?];
    let warp = DngWarpRectilinear {
        planes,
        rad,
        tangent,
        center,
    };
    if !warp.is_finite() {
        return None;
    }
    Some(warp)
}

impl DngWarpRectilinear {
    fn is_finite(&self) -> bool {
        self.rad
            .iter()
            .flat_map(|k| k.iter())
            .chain(self.tangent.iter().flat_map(|t| t.iter()))
            .chain(self.center.iter())
            .all(|v| v.is_finite())
    }
}

/// Map a parsed `WarpRectilinear` packet into an [`EmbeddedLensProfile`]
/// carrying the exact warp. Returns `None` for an identity packet or one
/// outside the sanity checks (center outside the image, `k0` outside
/// [`K0_RANGE`], a plane count the decoder cannot use).
pub fn lens_profile_from_warp_rectilinear(
    warp: &DngWarpRectilinear,
) -> Option<EmbeddedLensProfile> {
    if !(0.0..=1.0).contains(&warp.center[0]) || !(0.0..=1.0).contains(&warp.center[1]) {
        return None;
    }
    if warp.rad.len() != warp.planes || warp.tangent.len() != warp.planes || warp.planes == 2 {
        return None;
    }
    if warp.rad.iter().any(|k| !K0_RANGE.contains(&k[0])) {
        return None;
    }
    let identity = warp.rad.iter().all(|k| *k == [1.0, 0.0, 0.0, 0.0])
        && warp.tangent.iter().all(|t| *t == [0.0, 0.0]);
    if identity {
        return None;
    }
    let planes = warp
        .rad
        .iter()
        .zip(&warp.tangent)
        .map(|(radial, tangential)| DngWarpPlane {
            radial: *radial,
            tangential: *tangential,
        })
        .collect();
    Some(EmbeddedLensProfile {
        distortion: Vec::new(),
        // DNG carries no radial vignetting in the warp packets; GainMap-style
        // corrections are outside this contract.
        vignetting: Vec::new(),
        rectilinear_warp: Some(DngRectilinearWarp {
            planes,
            center: warp.center,
        }),
    })
}

/// Top-level entry: extract an [`EmbeddedLensProfile`] from the DNG opcode
/// lists of `path`, if any.
pub fn embedded_lens_profile_from_file(path: &Path) -> Option<EmbeddedLensProfile> {
    let lists = extract_opcode_lists(path)?;
    embedded_lens_profile_from_opcode_lists(&lists)
}

/// Map the extracted opcode-list bytes into a profile. Deterministic: the
/// first list with a usable `WarpRectilinear` record wins, in the order
/// OpcodeList3 (demosaiced image, where cameras put it), OpcodeList2,
/// OpcodeList1; within a list the first record wins.
pub fn embedded_lens_profile_from_opcode_lists(lists: &OpcodeLists) -> Option<EmbeddedLensProfile> {
    let profile_from = |bytes: Option<&[u8]>| -> Option<EmbeddedLensProfile> {
        let records = parse_opcode_list(bytes?)?;
        let record = records.iter().find(|r| r.id == OPCODE_WARP_RECTILINEAR)?;
        lens_profile_from_warp_rectilinear(&parse_warp_rectilinear_payload(&record.payload)?)
    };
    profile_from(lists.list3.as_deref())
        .or_else(|| profile_from(lists.list2.as_deref()))
        .or_else(|| profile_from(lists.list1.as_deref()))
}

/// Bounds-checked classic TIFF header/IFD accessor.
struct TiffReader<'a> {
    data: &'a [u8],
    little_endian: bool,
}

impl<'a> TiffReader<'a> {
    fn new(data: &'a [u8]) -> Option<Self> {
        let byte_order = data.get(0..2)?;
        let little_endian = match byte_order {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        let magic = read_u16_at(data, 2, little_endian)?;
        if magic != 42 {
            return None; // BigTIFF (43) and unknown variants are not walked.
        }
        if data.len() < 8 {
            return None;
        }
        Some(TiffReader {
            data,
            little_endian,
        })
    }

    fn u16(&self, offset: usize) -> Option<u16> {
        read_u16_at(self.data, offset, self.little_endian)
    }

    fn u32(&self, offset: usize) -> Option<u32> {
        read_u32_at(self.data, offset, self.little_endian)
    }

    fn u64(&self, offset: usize) -> Option<u64> {
        let b = slice_at(self.data, offset, 8)?;
        Some(if self.little_endian {
            u64::from_le_bytes(b.try_into().ok()?)
        } else {
            u64::from_be_bytes(b.try_into().ok()?)
        })
    }
}

fn read_u16_at(data: &[u8], offset: usize, little_endian: bool) -> Option<u16> {
    let b = slice_at(data, offset, 2)?;
    Some(if little_endian {
        u16::from_le_bytes(b.try_into().ok()?)
    } else {
        u16::from_be_bytes(b.try_into().ok()?)
    })
}

fn read_u32_at(data: &[u8], offset: usize, little_endian: bool) -> Option<u32> {
    let b = slice_at(data, offset, 4)?;
    Some(if little_endian {
        u32::from_le_bytes(b.try_into().ok()?)
    } else {
        u32::from_be_bytes(b.try_into().ok()?)
    })
}

/// A DNG `GainMap` (opcode 9): a grid of gains multiplied into a region of
/// the image, used by phone DNGs for per-channel lens shading.
///
/// Coordinates are those of the DNG SDK (`dng_gain_map_interpolator`): a
/// pixel `(row, col)` of an image `h x w` sits at
/// `((row + 0.5) / h, (col + 0.5) / w)`, which maps to the fractional map
/// index `(v - origin) / spacing`, clamped to the grid and interpolated
/// bilinearly.
#[derive(Debug, Clone, PartialEq)]
pub struct DngGainMap {
    /// Affected region `[top, left, bottom, right)` in image pixels.
    pub area: [u32; 4],
    /// First plane and plane count the map applies to.
    pub plane: u32,
    pub planes: u32,
    /// Row and column step inside the region (2 selects one CFA phase).
    pub row_pitch: u32,
    pub col_pitch: u32,
    /// Grid size (rows, columns) and the number of planes it carries.
    pub points: [u32; 2],
    pub map_planes: u32,
    /// Grid spacing and origin in relative image coordinates (v, h).
    pub spacing: [f64; 2],
    pub origin: [f64; 2],
    /// Gains, row-major, `map_planes` per grid point.
    pub gains: Vec<f32>,
}

impl DngGainMap {
    /// Interpolated gain at relative position `(v, h)` for map plane `plane`.
    fn gain_at(&self, v: f64, h: f64, plane: usize) -> f32 {
        let axis = |position: f64, axis: usize| -> (usize, usize, f32) {
            let index = (position - self.origin[axis]) / self.spacing[axis];
            let last = self.points[axis] as usize - 1;
            if index <= 0.0 {
                (0, 0, 0.0)
            } else if index as usize >= last {
                (last, last, 0.0)
            } else {
                let lo = index as usize;
                (lo, lo + 1, (index - lo as f64) as f32)
            }
        };
        let (r0, r1, fr) = axis(v, 0);
        let (c0, c1, fc) = axis(h, 1);
        let columns = self.points[1] as usize;
        let planes = self.map_planes as usize;
        let at = |r: usize, c: usize| self.gains[(r * columns + c) * planes + plane];
        let top = at(r0, c0) + (at(r0, c1) - at(r0, c0)) * fc;
        let bottom = at(r1, c0) + (at(r1, c1) - at(r1, c0)) * fc;
        top + (bottom - top) * fr
    }

    /// Multiply the map into `data`, an interleaved image `stride` pixels
    /// wide with `channels` planes per pixel. The map's coordinates are
    /// those of the active area `[top, left, height, width]` inside it (the
    /// DNG stage-2 image).
    pub fn apply(&self, data: &mut [f32], stride: usize, active: [usize; 4], channels: usize) {
        use rayon::prelude::*;
        let [origin_y, origin_x, h, w] = active;
        let [top, left, bottom, right] = self.area.map(|v| v as usize);
        let (bottom, right) = (bottom.min(h), right.min(w));
        let first = self.plane as usize;
        let last = (first + self.planes as usize).min(channels);
        if top >= bottom || left >= right || first >= last {
            return;
        }
        let (row_pitch, col_pitch) = (
            self.row_pitch.max(1) as usize,
            self.col_pitch.max(1) as usize,
        );
        data.par_chunks_mut(stride * channels)
            .skip(origin_y + top)
            .take(bottom - top)
            .enumerate()
            .filter(|(offset, _)| offset % row_pitch == 0)
            .for_each(|(offset, line)| {
                let v = ((top + offset) as f64 + 0.5) / h as f64;
                for col in (left..right).step_by(col_pitch) {
                    let u = (col as f64 + 0.5) / w as f64;
                    let pixel = (origin_x + col) * channels;
                    for p in first..last {
                        let map_plane = (p - first).min(self.map_planes as usize - 1);
                        line[pixel + p] *= self.gain_at(v, u, map_plane);
                    }
                }
            });
    }
}

/// Parse a `GainMap` payload: 10x u32 (top, left, bottom, right, plane,
/// planes, row pitch, column pitch, map rows, map columns), 4x f64 (spacing
/// v/h, origin v/h), u32 map planes, then the f32 gains.
pub fn parse_gain_map_payload(payload: &[u8]) -> Option<DngGainMap> {
    let mut r = BigEndianReader::new(payload);
    let area = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
    let (plane, planes) = (r.u32()?, r.u32()?);
    let (row_pitch, col_pitch) = (r.u32()?, r.u32()?);
    let points = [r.u32()?, r.u32()?];
    let spacing = [r.f64()?, r.f64()?];
    let origin = [r.f64()?, r.f64()?];
    let map_planes = r.u32()?;
    let samples = (points[0] as usize)
        .checked_mul(points[1] as usize)?
        .checked_mul(map_planes as usize)?;
    if samples == 0
        || samples > MAX_GAIN_MAP_SAMPLES
        || planes == 0
        || payload.len() != 76 + 4 * samples
        || !spacing.iter().chain(&origin).all(|v| v.is_finite())
        || spacing.iter().any(|&v| v <= 0.0)
    {
        return None;
    }
    let gains = (0..samples).map(|_| r.f32()).collect::<Option<Vec<_>>>()?;
    if !gains.iter().all(|g| g.is_finite() && *g >= 0.0) {
        return None;
    }
    Some(DngGainMap {
        area,
        plane,
        planes,
        row_pitch,
        col_pitch,
        points,
        map_planes,
        spacing,
        origin,
        gains,
    })
}

/// The `GainMap`s of a DNG's OpcodeList2 (applied to the linearized raw
/// data, before demosaic), in list order. Malformed maps are skipped.
pub fn raw_gain_maps_from_file(path: &Path) -> Vec<DngGainMap> {
    extract_opcode_lists(path)
        .map(|lists| raw_gain_maps_from_opcode_lists(&lists))
        .unwrap_or_default()
}

/// The `GainMap`s of `lists.list2`, in list order (see
/// [`raw_gain_maps_from_file`]). GainMaps in OpcodeList1 (stored raw data)
/// and OpcodeList3 (developed image) are not applied.
pub fn raw_gain_maps_from_opcode_lists(lists: &OpcodeLists) -> Vec<DngGainMap> {
    lists
        .list2
        .as_deref()
        .and_then(parse_opcode_list)
        .map(|ops| {
            ops.iter()
                .filter(|op| op.id == OPCODE_GAIN_MAP)
                .filter_map(|op| parse_gain_map_payload(&op.payload))
                .collect()
        })
        .unwrap_or_default()
}

/// Sequential big-endian reader over an opcode-list byte blob.
struct BigEndianReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BigEndianReader<'a> {
    fn f32(&mut self) -> Option<f32> {
        self.u32().map(f32::from_bits)
    }

    fn new(data: &'a [u8]) -> Self {
        BigEndianReader { data, pos: 0 }
    }

    fn u32(&mut self) -> Option<u32> {
        let b = self.data.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_be_bytes(b.try_into().ok()?))
    }

    fn f64(&mut self) -> Option<f64> {
        let b = self.data.get(self.pos..self.pos + 8)?;
        self.pos += 8;
        Some(f64::from_bits(u64::from_be_bytes(b.try_into().ok()?)))
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let b = self.data.get(self.pos..self.pos + len)?;
        self.pos += len;
        Some(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encode an f64 as big-endian bytes.
    fn be_f64(v: f64) -> [u8; 8] {
        v.to_bits().to_be_bytes()
    }

    /// Build a WarpRectilinear opcode record: framing + payload.
    fn warp_rectilinear_record(
        planes: u32,
        rad: &[[f64; 4]],
        tangent: &[[f64; 2]],
        center: [f64; 2],
    ) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&planes.to_be_bytes());
        // Per-plane interleaved layout (DNG spec): 4 radial + 2 tangential
        // f64 per plane, then the optical center.
        for (k, t) in rad.iter().zip(tangent.iter()) {
            for v in k {
                payload.extend_from_slice(&be_f64(*v));
            }
            for v in t {
                payload.extend_from_slice(&be_f64(*v));
            }
        }
        payload.extend_from_slice(&be_f64(center[0]));
        payload.extend_from_slice(&be_f64(center[1]));

        let mut record = Vec::new();
        record.extend_from_slice(&OPCODE_WARP_RECTILINEAR.to_be_bytes());
        record.extend_from_slice(&0x0103_0000u32.to_be_bytes()); // DNG 1.3
        record.extend_from_slice(&0u32.to_be_bytes()); // flags
        record.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        record.extend_from_slice(&payload);
        record
    }

    fn opcode_list(records: Vec<Vec<u8>>) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(records.len() as u32).to_be_bytes());
        for r in records {
            out.extend_from_slice(&r);
        }
        out
    }

    fn lists3(list3: Vec<u8>) -> OpcodeLists {
        OpcodeLists {
            list3: Some(list3),
            ..OpcodeLists::default()
        }
    }

    #[test]
    fn parses_warp_rectilinear_into_an_exact_warp() {
        // The packet a Samsung S23 writes into OpcodeList3.
        let k = [0.978, 0.07403, -0.09021, 0.03709];
        let record = warp_rectilinear_record(1, &[k], &[[0.0, 0.0]], [0.4935, 0.5167]);
        let profile = embedded_lens_profile_from_opcode_lists(&lists3(opcode_list(vec![record])))
            .expect("profile should decode");
        let warp = profile.rectilinear_warp.expect("exact warp");
        assert_eq!(warp.center, [0.4935, 0.5167]);
        assert_eq!(warp.planes.len(), 1);
        assert_eq!(warp.planes[0].radial, k);
        assert_eq!(warp.planes[0].tangential, [0.0, 0.0]);
        assert!(profile.distortion.is_empty() && profile.vignetting.is_empty());
    }

    #[test]
    fn list3_wins_over_lists_2_and_1() {
        let warp = |k1: f64| {
            opcode_list(vec![warp_rectilinear_record(
                1,
                &[[1.0, k1, 0.0, 0.0]],
                &[[0.0, 0.0]],
                [0.5, 0.5],
            )])
        };
        let k1_of = |lists: &OpcodeLists| {
            embedded_lens_profile_from_opcode_lists(lists)
                .and_then(|p| p.rectilinear_warp)
                .map(|w| w.planes[0].radial[1])
        };
        let all = OpcodeLists {
            list1: Some(warp(0.1)),
            list2: Some(warp(0.2)),
            list3: Some(warp(0.3)),
        };
        assert_eq!(k1_of(&all), Some(0.3));
        let no3 = OpcodeLists {
            list3: None,
            ..all.clone()
        };
        assert_eq!(k1_of(&no3), Some(0.2));
        let only1 = OpcodeLists {
            list1: all.list1.clone(),
            ..OpcodeLists::default()
        };
        assert_eq!(k1_of(&only1), Some(0.1));
    }

    #[test]
    fn three_plane_packet_keeps_every_plane() {
        let rad = [
            [1.0, 0.30, 0.0, 0.0],
            [1.0, 0.10, 0.0, 0.0],
            [1.0, 0.05, 0.0, 0.0],
        ];
        let record = warp_rectilinear_record(3, &rad, &[[0.0, 0.001]; 3], [0.5, 0.5]);
        let profile =
            embedded_lens_profile_from_opcode_lists(&lists3(opcode_list(vec![record]))).unwrap();
        let warp = profile.rectilinear_warp.unwrap();
        let radial: Vec<_> = warp.planes.iter().map(|p| p.radial).collect();
        assert_eq!(radial, rad);
        assert!(warp.planes.iter().all(|p| p.tangential == [0.0, 0.001]));
    }

    #[test]
    fn unknown_opcodes_are_skipped_and_fisheye_is_not_mapped() {
        // An unknown opcode (id 99) with an opaque payload precedes the warp.
        let mut unknown = Vec::new();
        unknown.extend_from_slice(&99u32.to_be_bytes());
        unknown.extend_from_slice(&0x0104_0000u32.to_be_bytes());
        unknown.extend_from_slice(&0u32.to_be_bytes());
        unknown.extend_from_slice(&3u32.to_be_bytes());
        unknown.extend_from_slice(&[1, 2, 3]);

        // Fisheye payload: [u32 planes=1][4x f64][2x f64 center].
        let mut fisheye = Vec::new();
        fisheye.extend_from_slice(&OPCODE_WARP_FISHEYE.to_be_bytes());
        fisheye.extend_from_slice(&0x0103_0000u32.to_be_bytes());
        fisheye.extend_from_slice(&0u32.to_be_bytes());
        fisheye.extend_from_slice(&((4 + 32 + 16) as u32).to_be_bytes());
        fisheye.extend_from_slice(&1u32.to_be_bytes());
        for _ in 0..4 {
            fisheye.extend_from_slice(&be_f64(1.0));
        }
        fisheye.extend_from_slice(&be_f64(0.5));
        fisheye.extend_from_slice(&be_f64(0.5));

        let warp = warp_rectilinear_record(1, &[[1.0, 0.1, 0.0, 0.0]], &[[0.0, 0.0]], [0.5, 0.5]);

        let list = opcode_list(vec![unknown, fisheye, warp]);
        let records = parse_opcode_list(&list).expect("framing should parse");
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].payload, vec![1, 2, 3]);

        let profile = embedded_lens_profile_from_opcode_lists(&lists3(list)).unwrap();
        assert_eq!(profile.rectilinear_warp.unwrap().planes[0].radial[1], 0.1);
    }

    #[test]
    fn malformed_and_out_of_range_packets_are_rejected() {
        let rejected = |record: Vec<u8>| {
            embedded_lens_profile_from_opcode_lists(&lists3(opcode_list(vec![record]))).is_none()
        };
        // Truncated list.
        assert!(parse_opcode_list(&[0, 0, 0, 1, 0]).is_none());
        // Center outside the image.
        assert!(rejected(warp_rectilinear_record(
            1,
            &[[1.0, 0.1, 0.0, 0.0]],
            &[[0.0, 0.0]],
            [1.2, 0.5]
        )));
        // Implausible k0 scale.
        assert!(rejected(warp_rectilinear_record(
            1,
            &[[3.0, 0.1, 0.0, 0.0]],
            &[[0.0, 0.0]],
            [0.5, 0.5]
        )));
        // Plane count 0.
        let zero_planes = warp_rectilinear_record(0, &[], &[], [0.5, 0.5]);
        let records = parse_opcode_list(&opcode_list(vec![zero_planes])).unwrap();
        assert!(parse_warp_rectilinear_payload(&records[0].payload).is_none());
        // Payload length disagreeing with the plane count.
        let mut short = warp_rectilinear_record(1, &[[1.0, 0.1, 0.0, 0.0]], &[[0.0; 2]], [0.5; 2]);
        short.truncate(short.len() - 8);
        let n = (short.len() - 16) as u32;
        short[12..16].copy_from_slice(&n.to_be_bytes());
        let records = parse_opcode_list(&opcode_list(vec![short])).unwrap();
        assert!(parse_warp_rectilinear_payload(&records[0].payload).is_none());
    }

    #[test]
    fn identity_packet_yields_no_profile() {
        let record = warp_rectilinear_record(1, &[[1.0, 0.0, 0.0, 0.0]], &[[0.0, 0.0]], [0.5, 0.5]);
        assert!(
            embedded_lens_profile_from_opcode_lists(&lists3(opcode_list(vec![record]))).is_none()
        );
    }

    /// Build a minimal little-endian classic TIFF:
    /// IFD0 -> { SubIFDs -> IFD1, next IFD = 0 }, IFD1 -> OpcodeList2.
    /// Returns the file bytes plus the expected opcode-list blob.
    fn make_tiff_with_opcode_list_in_subifd() -> Vec<u8> {
        let warp_record =
            warp_rectilinear_record(1, &[[1.0, 0.10, 0.02, 0.0]], &[[0.0, 0.0]], [0.5, 0.5]);
        let list = opcode_list(vec![warp_record]);

        // Layout plan (little-endian):
        // 0..8      header
        // 8..       IFD0: 1 entry (SubIFDs) + next=0
        // then      IFD1: 1 entry (OpcodeList2, count > 4, offset value)
        // then      list bytes
        let header_len = 8usize;
        let ifd0_len = 2 + 12 + 4;
        let ifd1_offset = header_len + ifd0_len;
        let ifd1_len = 2 + 12 + 4;
        let list_offset = ifd1_offset + ifd1_len;

        let mut out = Vec::new();
        out.extend_from_slice(b"II");
        out.extend_from_slice(&42u16.to_le_bytes());
        out.extend_from_slice(&(header_len as u32).to_le_bytes());

        // IFD0
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&TAG_SUB_IFDS.to_le_bytes());
        out.extend_from_slice(&TYPE_LONG.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(ifd1_offset as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());

        // IFD1
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&TAG_OPCODE_LIST2.to_le_bytes());
        out.extend_from_slice(&TYPE_UNDEFINED.to_le_bytes());
        out.extend_from_slice(&(list.len() as u32).to_le_bytes());
        out.extend_from_slice(&(list_offset as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());

        assert_eq!(out.len(), list_offset);
        out.extend_from_slice(&list);
        out
    }

    #[test]
    fn opcode_list_is_extracted_from_subifd() {
        let bytes = make_tiff_with_opcode_list_in_subifd();
        let lists = extract_opcode_lists_from_bytes(&bytes).expect("tiff should parse");
        assert!(lists.list1.is_none() && lists.list3.is_none());
        let list2 = lists.list2.clone().expect("opcode list 2 should be found");
        let records = parse_opcode_list(&list2).expect("records should parse");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, OPCODE_WARP_RECTILINEAR);
        let profile = embedded_lens_profile_from_opcode_lists(&lists).unwrap();
        assert_eq!(
            profile.rectilinear_warp.unwrap().planes[0].radial,
            [1.0, 0.10, 0.02, 0.0]
        );
    }

    /// Build a GainMap opcode record over `area` with a `rows x cols` grid
    /// spanning the image (spacing 1/(n-1), origin 0).
    #[allow(clippy::too_many_arguments)]
    fn gain_map_record(
        area: [u32; 4],
        plane: u32,
        planes: u32,
        pitch: [u32; 2],
        points: [u32; 2],
        map_planes: u32,
        gains: &[f32],
    ) -> Vec<u8> {
        let mut payload = Vec::new();
        for v in area
            .iter()
            .chain(&[plane, planes, pitch[0], pitch[1], points[0], points[1]])
        {
            payload.extend_from_slice(&v.to_be_bytes());
        }
        for v in [
            1.0 / f64::from(points[0] - 1),
            1.0 / f64::from(points[1] - 1),
            0.0,
            0.0,
        ] {
            payload.extend_from_slice(&be_f64(v));
        }
        payload.extend_from_slice(&map_planes.to_be_bytes());
        for g in gains {
            payload.extend_from_slice(&g.to_bits().to_be_bytes());
        }
        let mut record = Vec::new();
        record.extend_from_slice(&OPCODE_GAIN_MAP.to_be_bytes());
        record.extend_from_slice(&0x0103_0000u32.to_be_bytes());
        record.extend_from_slice(&1u32.to_be_bytes()); // optional
        record.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        record.extend_from_slice(&payload);
        record
    }

    #[test]
    fn gain_maps_come_from_list2_in_order() {
        let first = gain_map_record([0, 0, 4, 4], 0, 1, [2, 2], [2, 2], 1, &[1.0, 2.0, 3.0, 4.0]);
        let second = gain_map_record([1, 1, 4, 4], 0, 1, [2, 2], [2, 2], 1, &[2.0; 4]);
        let warp = warp_rectilinear_record(1, &[[1.0, 0.01, 0.0, 0.0]], &[[0.0, 0.0]], [0.5, 0.5]);
        let lists = OpcodeLists {
            list2: Some(opcode_list(vec![first, warp, second])),
            list3: Some(opcode_list(vec![gain_map_record(
                [0, 0, 4, 4],
                0,
                1,
                [1, 1],
                [2, 2],
                1,
                &[9.0; 4],
            )])),
            ..OpcodeLists::default()
        };
        let maps = raw_gain_maps_from_opcode_lists(&lists);
        assert_eq!(maps.len(), 2);
        assert_eq!(maps[0].area, [0, 0, 4, 4]);
        assert_eq!(maps[0].row_pitch, 2);
        assert_eq!(maps[0].points, [2, 2]);
        assert_eq!(maps[0].gains, vec![1.0, 2.0, 3.0, 4.0]);
        assert_eq!(maps[1].area, [1, 1, 4, 4]);
        // List3 maps run on the developed image and are not raw shading.
        assert!(raw_gain_maps_from_opcode_lists(&lists3(opcode_list(vec![]))).is_empty());
    }

    #[test]
    fn gain_map_scales_its_cfa_phase_with_bilinear_dng_coordinates() {
        // 2x2 grid over a 4x4 mosaic, phase (row 1, col 0) only. Pixel
        // (r, c) sits at ((r + 0.5) / 4, (c + 0.5) / 4) in map units.
        let record = gain_map_record([1, 0, 4, 4], 0, 1, [2, 2], [2, 2], 1, &[1.0, 2.0, 3.0, 5.0]);
        let map = parse_opcode_list(&opcode_list(vec![record]))
            .and_then(|ops| parse_gain_map_payload(&ops[0].payload))
            .unwrap();
        let mut data = vec![1.0f32; 16];
        map.apply(&mut data, 4, [0, 0, 4, 4], 1);
        let expected = |r: f32, c: f32| {
            let (v, u) = ((r + 0.5) / 4.0, (c + 0.5) / 4.0);
            let top = 1.0 + (2.0 - 1.0) * u;
            let bottom = 3.0 + (5.0 - 3.0) * u;
            top + (bottom - top) * v
        };
        for r in 0..4 {
            for c in 0..4 {
                let got = data[r * 4 + c];
                if r % 2 == 1 && c % 2 == 0 {
                    assert!(
                        (got - expected(r as f32, c as f32)).abs() < 1e-6,
                        "({r},{c}) {got}"
                    );
                } else {
                    assert_eq!(got, 1.0, "({r},{c}) is another CFA phase");
                }
            }
        }
    }

    #[test]
    fn gain_map_uses_active_area_coordinates_and_clamps_outside_the_grid() {
        // A 6x6 buffer whose active area starts at (1, 2) and is 4x4. The
        // grid covers only the left half of the image (spacing 1/2 with two
        // points), so columns right of it clamp to the last grid column.
        let mut payload = Vec::new();
        for v in [0u32, 0, 4, 4, 0, 1, 1, 1, 2, 2] {
            payload.extend_from_slice(&v.to_be_bytes());
        }
        for v in [1.0f64, 0.5, 0.0, 0.0] {
            payload.extend_from_slice(&be_f64(v));
        }
        payload.extend_from_slice(&1u32.to_be_bytes());
        for g in [2.0f32, 4.0, 2.0, 4.0] {
            payload.extend_from_slice(&g.to_bits().to_be_bytes());
        }
        let map = parse_gain_map_payload(&payload).unwrap();
        let mut data = vec![1.0f32; 36];
        map.apply(&mut data, 6, [1, 2, 4, 4], 1);
        // Outside the active area: untouched.
        assert_eq!(data[0], 1.0);
        assert_eq!(data[6 + 1], 1.0);
        // Active column 0 sits at u = 0.125 -> index 0.25 -> gain 2.5.
        assert!((data[6 + 2] - 2.5).abs() < 1e-6);
        // Active column 3 sits at u = 0.875 -> beyond the grid -> gain 4.
        assert_eq!(data[4 * 6 + 5], 4.0);
    }

    #[test]
    fn malformed_gain_maps_are_rejected() {
        let good = gain_map_record([0, 0, 4, 4], 0, 1, [1, 1], [2, 2], 1, &[1.0; 4]);
        let payload = |record: &[u8]| record[16..].to_vec();
        assert!(parse_gain_map_payload(&payload(&good)).is_some());
        // Truncated gains.
        let mut short = payload(&good);
        short.truncate(short.len() - 4);
        assert!(parse_gain_map_payload(&short).is_none());
        // Negative or non-finite gain.
        let negative = gain_map_record(
            [0, 0, 4, 4],
            0,
            1,
            [1, 1],
            [2, 2],
            1,
            &[1.0, -1.0, 1.0, 1.0],
        );
        assert!(parse_gain_map_payload(&payload(&negative)).is_none());
        let nan = gain_map_record([0, 0, 4, 4], 0, 1, [1, 1], [2, 2], 1, &[f32::NAN; 4]);
        assert!(parse_gain_map_payload(&payload(&nan)).is_none());
        // Zero planes.
        let zero = gain_map_record([0, 0, 4, 4], 0, 0, [1, 1], [2, 2], 1, &[1.0; 4]);
        assert!(parse_gain_map_payload(&payload(&zero)).is_none());
        // Zero spacing (a single-point axis has spacing 1/0 = inf above;
        // build it explicitly).
        let mut flat = payload(&good);
        flat[40..48].copy_from_slice(&be_f64(0.0));
        assert!(parse_gain_map_payload(&flat).is_none());
    }

    #[test]
    fn offsets_near_the_end_of_the_address_space_are_errors() {
        // One directory whose only entry is a LONG8 `SubIFDs` offset.
        let mut tiff = b"II\x2a\x00\x08\x00\x00\x00\x01\x00".to_vec();
        tiff.extend_from_slice(&TAG_SUB_IFDS.to_le_bytes());
        tiff.extend_from_slice(&TYPE_LONG8.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        let at = tiff.len();
        for offset in [u64::MAX, u64::MAX - 1, u64::MAX - 7, 1 << 63] {
            tiff.truncate(at);
            tiff.extend_from_slice(&offset.to_le_bytes());
            assert_eq!(extract_opcode_lists_from_bytes(&tiff), None);
        }
    }

    #[test]
    fn non_tiff_bytes_yield_none() {
        assert!(extract_opcode_lists_from_bytes(b"not a tiff at all").is_none());
        // BigTIFF magic is not walked.
        assert!(
            extract_opcode_lists_from_bytes(&[0x49, 0x49, 43, 0, 8, 0, 0, 0, 0, 0, 0, 0]).is_none()
        );
    }
}
