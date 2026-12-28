//! Rawloader's lossless JPEG reader stops at the first restart marker.
//! Decode row-aligned restart intervals in packed LinearRaw DNGs as independent
//! lossless scans, resetting the entropy state and pixel predictor together.

use std::{
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

const SOF3: u8 = 0xc3;
const DRI: u8 = 0xdd;
const SOS: u8 = 0xda;
const EOI: u8 = 0xd9;

/// Decodes a RAW file's sensor data: DNG through `raw::dng` (row-aligned
/// restart intervals in packed LinearRaw strips through the parallel
/// interval decoder below), other formats through `raw::legacy`.
pub(super) fn decode(path: &Path) -> io::Result<super::sensor::SensorImage> {
    let bytes = crate::input_guard::read_regular_file(path)?;
    if !super::dng::is_dng(&bytes) {
        return super::legacy::decode_file(path).map_err(io::Error::other);
    }
    let mut cursor = io::Cursor::new(&bytes[..]);
    if let Some((offset, length)) = primary_linear_strip(&mut cursor)? {
        let jpeg = usize::try_from(offset)
            .ok()
            .zip(usize::try_from(length).ok())
            .and_then(|(o, l)| bytes.get(o..o.checked_add(l)?))
            .ok_or_else(|| invalid("truncated LinearRaw JPEG strip"))?;
        if let Some(samples) = decode_restart_scan(jpeg)? {
            let mut image = super::dng::decode(&bytes, true).map_err(io::Error::other)?;
            if (image.width, image.height, image.cpp)
                != (usize::from(samples.width), usize::from(samples.height), 3)
            {
                return Err(invalid(
                    "LinearRaw JPEG dimensions disagree with the RAW directory",
                ));
            }
            image.data = super::sensor::SensorData::Integer(samples.pixels);
            return Ok(image);
        }
    }
    super::dng::decode(&bytes, false).map_err(io::Error::other)
}

#[derive(Default)]
struct PrimaryDirectory {
    compression: Option<u32>,
    photometric: Option<u32>,
    channels: Option<u32>,
    strip: Option<u32>,
    length: Option<u32>,
    planar: Option<u32>,
    reduced: bool,
    is_dng: bool,
    custom_tone: bool,
}

impl PrimaryDirectory {
    fn linear_rgb(&self) -> bool {
        self.is_dng && self.photometric == Some(34892) && self.channels == Some(3)
    }

    fn permits_shadow_rendering(&self) -> bool {
        self.linear_rgb() && !self.reduced && !self.custom_tone
    }
}

pub(super) fn permits_linear_shadow_rendering(path: &Path) -> bool {
    let Ok(file) = crate::input_guard::open_regular_file(path) else {
        return false;
    };
    primary_directory(&mut BufReader::new(file))
        .ok()
        .flatten()
        .is_some_and(|dir| dir.permits_shadow_rendering())
}

// Reading the directory alone avoids buffering every unrelated DNG twice.
fn primary_directory(file: &mut (impl Read + Seek)) -> io::Result<Option<PrimaryDirectory>> {
    let mut header = [0; 8];
    file.read_exact(&mut header)?;
    let little = match &header[..4] {
        b"II\x2a\x00" => true,
        b"MM\x00\x2a" => false,
        _ => return Ok(None),
    };
    let short = |b: [u8; 2]| {
        if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let long = |b: [u8; 4]| {
        if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    file.seek(SeekFrom::Start(
        long(header[4..8].try_into().unwrap()).into(),
    ))?;
    let mut count = [0; 2];
    file.read_exact(&mut count)?;
    let count = short(count);
    let mut dir = PrimaryDirectory {
        planar: Some(1),
        ..Default::default()
    };
    for _ in 0..count {
        let mut entry = [0; 12];
        file.read_exact(&mut entry)?;
        let tag = short(entry[..2].try_into().unwrap());
        let kind = short(entry[2..4].try_into().unwrap());
        let count = long(entry[4..8].try_into().unwrap());
        let value = match (kind, count) {
            (3, 1) => Some(u32::from(short(entry[8..10].try_into().unwrap()))),
            (4, 1) => Some(long(entry[8..12].try_into().unwrap())),
            _ => None,
        };
        match tag {
            254 => dir.reduced = value.is_some_and(|v| v & 1 != 0),
            259 => dir.compression = value,
            262 => dir.photometric = value,
            273 => dir.strip = value,
            277 => dir.channels = value,
            279 => dir.length = value,
            284 => dir.planar = value,
            50706 => dir.is_dng = kind == 1 && count == 4,
            // Defer to an embedded tone curve or a non-Auto DefaultBlackRender.
            50940 => dir.custom_tone = true,
            51110 => dir.custom_tone |= value != Some(0),
            _ => {}
        }
    }
    Ok(Some(dir))
}

// Only the primary, interleaved, single-strip LinearRaw layout is routed here.
fn primary_linear_strip(file: &mut (impl Read + Seek)) -> io::Result<Option<(u64, u64)>> {
    Ok(primary_directory(file)?
        .filter(|dir| dir.linear_rgb() && dir.compression == Some(7) && dir.planar == Some(1))
        .and_then(|dir| dir.strip.zip(dir.length))
        .map(|(offset, length)| (offset.into(), length.into())))
}

struct Samples {
    width: u16,
    height: u16,
    pixels: Vec<u16>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn word(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn decode_restart_scan(jpeg: &[u8]) -> io::Result<Option<Samples>> {
    decode_restart_scan_with(jpeg, true)
}

/// `fast = false` forces the jpeg_decoder path (the oracle in tests).
fn decode_restart_scan_with(jpeg: &[u8], fast: bool) -> io::Result<Option<Samples>> {
    if !jpeg.starts_with(&[0xff, 0xd8]) {
        return Ok(None);
    }
    let mut header = vec![0xff, 0xd8];
    let mut frame = None;
    let mut restart = 0;
    let mut pos = 2;
    loop {
        let marker = jpeg
            .get(pos..pos + 4)
            .ok_or_else(|| invalid("truncated JPEG header"))?;
        if marker[0] != 0xff || word(&marker[2..]) < 2 {
            return Err(invalid("invalid JPEG marker or length"));
        }
        let end = pos + 2 + usize::from(word(&marker[2..]));
        let packet = jpeg
            .get(pos..end)
            .ok_or_else(|| invalid("truncated JPEG marker"))?;
        match marker[1] {
            SOF3 if packet.len() == 19 => {
                let precision = packet[4];
                let height = word(&packet[5..]);
                let width = word(&packet[7..]);
                let interleaved = packet[9] == 3 && [11, 14, 17].iter().all(|&i| packet[i] == 0x11);
                frame = Some((header.len() + 5, width, height, precision, interleaved));
            }
            DRI if packet.len() == 6 => restart = word(&packet[4..]),
            _ => {}
        }
        if marker[1] != DRI {
            header.extend_from_slice(packet);
        }
        pos = end;
        if marker[1] == SOS {
            if restart == 0 {
                return Ok(None);
            }
            let Some((height_offset, width, height, depth, interleaved)) = frame else {
                return Ok(None);
            };
            // Each interval must contain complete rows from the same scan.
            // Keep the legacy decoder responsible for other JPEG frame types.
            if !interleaved
                || packet.len() != 14
                || packet[4] != 3
                || packet[13] != 0
                || !(9..=16).contains(&depth)
                || width == 0
                || height == 0
                || restart % width != 0
            {
                return Err(invalid(
                    "unsupported lossless LinearRaw JPEG restart layout",
                ));
            }
            let rows = restart / width;
            let pixels = decode_intervals(
                &header,
                height_offset,
                &jpeg[pos..],
                (width, height, rows, depth),
                fast,
            )?;
            return Ok(Some(Samples {
                width,
                height,
                pixels,
            }));
        }
    }
}

fn decode_intervals(
    header: &[u8],
    height_offset: usize,
    entropy: &[u8],
    (width, height, rows, depth): (u16, u16, u16, u8),
    use_fast: bool,
) -> io::Result<Vec<u16>> {
    // 2026-12-09: the restart intervals are independent lossless JPEGs, so
    // they decode in parallel (a set with fewer DNGs than cores left most
    // cores idle during load). The marker scan runs first and records the
    // intervals; the decoded samples are concatenated in interval order, so
    // the output is the same. Error precedence matches the sequential
    // decoder: a decode or sample error in an earlier interval wins over a
    // marker error found later in the scan.
    use rayon::prelude::*;
    let pixel_count = usize::from(width) * usize::from(height);
    let sample_count = pixel_count
        .checked_mul(3)
        .ok_or_else(|| invalid("LinearRaw dimensions overflow"))?;
    let mut intervals = Vec::new();
    let mut scan_error = None;
    let mut start = 0;
    let mut scan = 0;
    let mut left = height;
    let mut interval = 0u8;
    let mut finished = false;
    while let Some(skip) = entropy[scan..].iter().position(|&b| b == 0xff) {
        let end = scan + skip;
        scan = end + 1;
        while entropy.get(scan) == Some(&0xff) {
            scan += 1;
        }
        let Some(&marker) = entropy.get(scan) else {
            scan_error = Some(invalid("truncated JPEG entropy marker"));
            break;
        };
        scan += 1;
        if marker == 0 {
            // FF00 is an escaped FF within the entropy payload.
            continue;
        }
        let expected = if left <= rows { EOI } else { 0xd0 + interval };
        if marker != expected {
            scan_error = Some(invalid("incorrect lossless JPEG restart sequence"));
            break;
        }
        let height = left.min(rows);
        intervals.push((start, end, height));
        if marker == EOI {
            finished = true;
            break;
        }
        left -= height;
        interval = (interval + 1) % 8;
        start = scan;
    }
    let fast = use_fast
        .then(|| FastLossless::parse(header, depth))
        .flatten();
    let decode = |&(start, end, height): &(usize, usize, u16)| -> io::Result<Vec<u16>> {
        let count = usize::from(width) * usize::from(height) * 3;
        let sample_max = (1u32 << depth) - 1;
        if let Some(samples) = fast
            .as_ref()
            .and_then(|fast| fast.decode(&entropy[start..end], usize::from(width), count))
        {
            if samples.iter().any(|&v| u32::from(v) > sample_max) {
                return Err(invalid("lossless JPEG sample exceeds the coded precision"));
            }
            return Ok(samples);
        }
        // One contiguous JPEG (header, entropy, EOI): the decoder reads it
        // through a plain slice instead of a `Chain` of cursors, whose
        // per-byte reads were ~20% of the decode (2026-12-09). Same bytes.
        let mut jpeg = Vec::with_capacity(header.len() + (end - start) + 2);
        jpeg.extend_from_slice(header);
        jpeg[height_offset..height_offset + 2].copy_from_slice(&height.to_be_bytes());
        jpeg.extend_from_slice(&entropy[start..end]);
        jpeg.extend_from_slice(&[0xff, EOI]);
        let data: &[u8] = &jpeg;
        let mut decoder = jpeg_decoder::Decoder::new(data);
        decoder.set_max_decoding_buffer_size(count * 2);
        let decoded = decoder.decode().map_err(io::Error::other)?;
        if decoded.len() != count * 2 {
            return Err(invalid("incorrect lossless JPEG interval size"));
        }
        let samples: Vec<u16> = decoded
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| u16::from_ne_bytes(*bytes))
            .collect();
        if samples.iter().any(|&v| u32::from(v) > sample_max) {
            return Err(invalid("lossless JPEG sample exceeds the coded precision"));
        }
        Ok(samples)
    };
    let decoded: Vec<io::Result<Vec<u16>>> = intervals.par_iter().map(decode).collect();
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(sample_count)
        .map_err(io::Error::other)?;
    for part in decoded {
        pixels.extend_from_slice(&part?);
    }
    if let Some(error) = scan_error {
        return Err(error);
    }
    if finished {
        Ok(pixels)
    } else {
        Err(invalid("missing lossless JPEG end marker"))
    }
}

/// Fused decoder for the restart intervals (2026-12-09 render-speed work):
/// Huffman decode, prediction and interleaving in one pass straight into
/// `u16` samples. `jpeg_decoder` made separate passes (per-component
/// difference vectors, prediction, interleave, native-endian bytes) and was
/// ~8% of a cold VV-037 export. Lossless decoding has one correct result;
/// this decoder follows jpeg_decoder's conventions (ITU T.81 H.1.2.1
/// prediction with the first-pixel `1 << (P - 1)`, category 16 = 32768,
/// modulo-2^16 samples, zero bits after the entropy data) and returns
/// `None` for anything outside the routed layout (missing or malformed
/// tables, an undecodable code), which then takes the jpeg_decoder path so
/// errors and edge cases stay exactly as they were.
struct FastLossless {
    /// DC Huffman table per scan component, in scan (= output) order.
    tables: [Huffman; 3],
    predictor: u8,
    first: i32,
}

#[derive(Clone)]
struct Huffman {
    /// `(value, code length)` for every `LUT_BITS`-bit prefix; length 0
    /// when the code is longer.
    lut: Vec<(u8, u8)>,
    /// Per code length - 1: the largest code (-1 when none) and the value
    /// index offset (T.81 F.2.2.3 MAXCODE / VALPTR - MINCODE).
    maxcode: [i32; 16],
    delta: [i32; 16],
    values: Vec<u8>,
}

const LUT_BITS: u32 = 9;

impl Huffman {
    fn new(counts: &[u8], values: &[u8]) -> Option<Self> {
        let total: usize = counts.iter().map(|&c| usize::from(c)).sum();
        if total > 256 || values.len() < total {
            return None;
        }
        let mut lut = vec![(0u8, 0u8); 1 << LUT_BITS];
        let mut maxcode = [-1i32; 16];
        let mut delta = [0i32; 16];
        let (mut code, mut index) = (0u32, 0usize);
        for (len_minus_1, &count) in counts.iter().enumerate() {
            let len = len_minus_1 as u32 + 1;
            if count > 0 {
                delta[len_minus_1] = index as i32 - code as i32;
                for _ in 0..count {
                    // jpeg_decoder rejects a table that assigns an
                    // all-ones code; leave such tables to it.
                    if code + 1 >= 1 << len {
                        return None;
                    }
                    if len <= LUT_BITS {
                        let shift = LUT_BITS - len;
                        let base = (code << shift) as usize;
                        for slot in &mut lut[base..base + (1 << shift)] {
                            *slot = (values[index], len as u8);
                        }
                    }
                    code += 1;
                    index += 1;
                }
                maxcode[len_minus_1] = code as i32 - 1;
            }
            code <<= 1;
        }
        Some(Self {
            lut,
            maxcode,
            delta,
            values: values[..total].to_vec(),
        })
    }
}

/// MSB-first bit reader over unstuffed entropy bytes, then zero bits.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buffer: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    #[inline]
    fn refill(&mut self) {
        while self.count <= 56 {
            let byte = match self.data.get(self.pos) {
                Some(&0xff) => {
                    // The interval's entropy bytes hold only stuffed FF 00.
                    self.pos += 2;
                    0xff
                }
                Some(&byte) => {
                    self.pos += 1;
                    byte
                }
                None => 0,
            };
            self.buffer |= u64::from(byte) << (56 - self.count);
            self.count += 8;
        }
    }

    #[inline]
    fn peek(&self, n: u32) -> u32 {
        (self.buffer >> (64 - n)) as u32
    }

    #[inline]
    fn consume(&mut self, n: u32) {
        self.buffer <<= n;
        self.count -= n;
    }

    #[inline]
    fn decode(&mut self, table: &Huffman) -> Option<u8> {
        if self.count < 16 {
            self.refill();
        }
        let (value, len) = table.lut[self.peek(LUT_BITS) as usize];
        if len > 0 {
            self.consume(u32::from(len));
            return Some(value);
        }
        let bits = self.peek(16) as i32;
        for len in LUT_BITS + 1..=16 {
            let code = bits >> (16 - len);
            if code <= table.maxcode[len as usize - 1] {
                self.consume(len);
                let index = code + table.delta[len as usize - 1];
                return table.values.get(usize::try_from(index).ok()?).copied();
            }
        }
        None
    }

    #[inline]
    fn difference(&mut self, table: &Huffman) -> Option<i32> {
        let category = self.decode(table)?;
        Some(match category {
            0 => 0,
            1..=15 => {
                let n = u32::from(category);
                if self.count < n {
                    self.refill();
                }
                let value = self.peek(n) as i32;
                self.consume(n);
                if value < 1 << (n - 1) {
                    value - (1 << n) + 1
                } else {
                    value
                }
            }
            16 => 32768,
            _ => return None,
        })
    }
}

impl FastLossless {
    /// The routed header: SOI, then segments (DHT among them), SOF3 and
    /// SOS last, as assembled by [`decode_restart_scan`].
    fn parse(header: &[u8], precision: u8) -> Option<Self> {
        let mut dc: [Option<Huffman>; 4] = [None, None, None, None];
        let mut frame_ids = None;
        let mut pos = 2;
        while pos + 4 <= header.len() {
            let marker = header[pos + 1];
            let end = pos + 2 + usize::from(word(&header[pos + 2..]));
            let body = header.get(pos + 4..end)?;
            match marker {
                0xc4 => {
                    let mut at = 0;
                    while at < body.len() {
                        let class_id = body[at];
                        let counts = body.get(at + 1..at + 17)?;
                        let total: usize = counts.iter().map(|&c| usize::from(c)).sum();
                        let values = body.get(at + 17..at + 17 + total)?;
                        if class_id >> 4 == 0 {
                            *dc.get_mut(usize::from(class_id & 0x0f))? =
                                Some(Huffman::new(counts, values)?);
                        }
                        at += 17 + total;
                    }
                }
                SOF3 => frame_ids = Some([body[6], body[9], body[12]]),
                SOS => {
                    // Ns = 3, then (Cs, Td/Ta) x 3, Ss, Se, Ah/Al.
                    let ids = frame_ids?;
                    if body.len() != 10 || body[0] != 3 || body[9] != 0 {
                        return None;
                    }
                    let mut tables = Vec::with_capacity(3);
                    for k in 0..3 {
                        if body[1 + 2 * k] != ids[k] {
                            return None;
                        }
                        tables.push(dc.get(usize::from(body[2 + 2 * k] >> 4))?.clone()?);
                    }
                    let predictor = body[7];
                    if !(1..=7).contains(&predictor) || precision < 2 {
                        return None;
                    }
                    let tables: [Huffman; 3] = tables.try_into().ok()?;
                    return Some(Self {
                        tables,
                        predictor,
                        first: 1 << (precision - 1),
                    });
                }
                _ => {}
            }
            pos = end;
        }
        None
    }

    /// Decode one interval of `count` interleaved RGB samples, `width`
    /// pixels per row.
    fn decode(&self, entropy: &[u8], width: usize, count: usize) -> Option<Vec<u16>> {
        let mut bits = Bits {
            data: entropy,
            pos: 0,
            buffer: 0,
            count: 0,
        };
        let mut out = vec![0u16; count];
        let row = width * 3;
        if width == 0 || !count.is_multiple_of(row) {
            return None;
        }
        for (y, x) in (0..count / row).flat_map(|y| (0..width).map(move |x| (y, x))) {
            let p = y * width + x;
            for c in 0..3 {
                let diff = bits.difference(&self.tables[c])?;
                let i = 3 * p + c;
                let prediction = if x == 0 && y == 0 {
                    self.first
                } else if y == 0 {
                    i32::from(out[i - 3])
                } else if x == 0 {
                    i32::from(out[i - row])
                } else {
                    let (ra, rb, rc) = (
                        i32::from(out[i - 3]),
                        i32::from(out[i - row]),
                        i32::from(out[i - row - 3]),
                    );
                    match self.predictor {
                        1 => ra,
                        2 => rb,
                        3 => rc,
                        4 => ra + rb - rc,
                        5 => ra + ((rb - rc) >> 1),
                        6 => rb + ((ra - rc) >> 1),
                        _ => (ra + rb) / 2,
                    }
                };
                out[i] = ((prediction + diff) & 0xffff) as u16;
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn automatic_black_rendering_respects_raw_layout_and_profile_tags() {
        let allows = |photometric, extra: &[[u16; 6]]| {
            let mut data = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
            data.extend((3 + extra.len() as u16).to_le_bytes());
            let tags = [
                [262, 3, 1, 0, photometric, 0],
                [277, 3, 1, 0, 3, 0],
                [50706, 1, 4, 0, 0x0501, 0],
            ];
            for entry in tags.iter().chain(extra) {
                data.extend(entry.iter().flat_map(|value| value.to_le_bytes()));
            }
            primary_directory(&mut Cursor::new(data))
                .unwrap()
                .unwrap()
                .permits_shadow_rendering()
        };
        assert!(allows(34892, &[]));
        assert!(allows(34892, &[[51110, 4, 1, 0, 0, 0]]));
        assert!(!allows(34892, &[[51110, 4, 1, 0, 1, 0]]));
        assert!(!allows(34892, &[[50940, 11, 4, 0, 100, 0]]));
        assert!(!allows(34892, &[[254, 4, 1, 0, 1, 0]]));
        assert!(!allows(32803, &[]));
    }

    fn two_row_scan() -> Vec<u8> {
        let mut jpeg = vec![0xff, 0xd8];
        jpeg.extend([
            0xff, SOF3, 0, 17, 12, 0, 2, 0, 2, 3, 0, 0x11, 0, 1, 0x11, 0, 2, 0x11, 0,
        ]);
        // DC table category 0 = 0; category 1 = 10.
        jpeg.extend([0xff, 0xc4, 0, 21, 0, 1, 1]);
        jpeg.extend([0; 14]);
        jpeg.extend([0, 1]);
        jpeg.extend([0xff, DRI, 0, 4, 0, 2]);
        jpeg.extend([0xff, SOS, 0, 12, 3, 0, 0, 1, 0, 2, 0, 1, 0, 0]);
        jpeg.extend([0xa0, 0xff, 0xd0, 0x80, 0xff, EOI]);
        jpeg
    }

    #[test]
    fn resets_pixel_prediction_at_each_restart() {
        let got = decode_restart_scan(&two_row_scan()).unwrap().unwrap();
        assert_eq!((got.width, got.height), (2, 2));
        assert_eq!(
            got.pixels,
            [2049, 2048, 2048, 2049, 2048, 2048, 2047, 2048, 2048, 2047, 2048, 2048]
        );
    }

    /// Canonical codes for `lengths[symbol]` (0 = unused), T.81 C.2.
    fn canonical(lengths: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<(u32, u8)>) {
        let mut counts = vec![0u8; 16];
        let mut values = Vec::new();
        for len in 1..=16u8 {
            for (symbol, &l) in lengths.iter().enumerate() {
                if l == len {
                    counts[len as usize - 1] += 1;
                    values.push(symbol as u8);
                }
            }
        }
        let mut codes = vec![(0u32, 0u8); lengths.len()];
        let mut code = 0u32;
        let mut k = 0;
        for len in 1..=16u8 {
            for _ in 0..counts[len as usize - 1] {
                codes[values[k] as usize] = (code, len);
                code += 1;
                k += 1;
            }
            code <<= 1;
        }
        (counts, values, codes)
    }

    struct Writer {
        out: Vec<u8>,
        acc: u64,
        n: u32,
    }

    impl Writer {
        fn put(&mut self, value: u32, len: u32) {
            for b in (0..len).rev() {
                self.acc = (self.acc << 1) | u64::from((value >> b) & 1);
                self.n += 1;
                if self.n == 8 {
                    let byte = self.acc as u8;
                    self.out.push(byte);
                    if byte == 0xff {
                        self.out.push(0);
                    }
                    self.acc = 0;
                    self.n = 0;
                }
            }
        }
        fn flush(&mut self) {
            while self.n != 0 {
                self.put(1, 1);
            }
        }
    }

    /// A lossless 3-component scan with `rows`-row restart intervals.
    #[allow(clippy::too_many_arguments)]
    fn encode(
        samples: &[u16],
        width: usize,
        height: usize,
        rows: usize,
        precision: u8,
        predictor: u8,
        tables: [&[u8]; 2],
        selectors: [u8; 3],
    ) -> Vec<u8> {
        let mut jpeg = vec![0xff, 0xd8];
        jpeg.extend([0xff, SOF3, 0, 17, precision]);
        jpeg.extend((height as u16).to_be_bytes());
        jpeg.extend((width as u16).to_be_bytes());
        jpeg.extend([3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0]);
        let mut codes = Vec::new();
        for (id, lengths) in tables.iter().enumerate() {
            let (counts, values, c) = canonical(lengths);
            jpeg.extend([0xff, 0xc4]);
            jpeg.extend(((2 + 17 + values.len()) as u16).to_be_bytes());
            jpeg.push(id as u8);
            jpeg.extend(&counts);
            jpeg.extend(&values);
            codes.push(c);
        }
        jpeg.extend([0xff, DRI, 0, 4]);
        jpeg.extend(((rows * width) as u16).to_be_bytes());
        jpeg.extend([0xff, SOS, 0, 12, 3]);
        for (k, &sel) in selectors.iter().enumerate() {
            jpeg.extend([k as u8 + 1, sel << 4]);
        }
        jpeg.extend([predictor, 0, 0]);
        let row = width * 3;
        for (interval, chunk) in samples.chunks(rows * row).enumerate() {
            let mut w = Writer {
                out: Vec::new(),
                acc: 0,
                n: 0,
            };
            let at = |i: usize| i32::from(chunk[i]);
            for i in 0..chunk.len() {
                let (p, c) = (i / 3, i % 3);
                let (x, y) = (p % width, p / width);
                let pred = if x == 0 && y == 0 {
                    1 << (precision - 1)
                } else if y == 0 {
                    at(i - 3)
                } else if x == 0 {
                    at(i - row)
                } else {
                    let (ra, rb, rc) = (at(i - 3), at(i - row), at(i - row - 3));
                    match predictor {
                        1 => ra,
                        2 => rb,
                        3 => rc,
                        4 => ra + rb - rc,
                        5 => ra + ((rb - rc) >> 1),
                        6 => rb + ((ra - rc) >> 1),
                        _ => (ra + rb) / 2,
                    }
                };
                let mut diff = (at(i) - pred).rem_euclid(65536);
                if diff > 32768 {
                    diff -= 65536;
                }
                let category = if diff == 32768 {
                    16
                } else {
                    32 - diff.unsigned_abs().leading_zeros()
                };
                let (code, len) = codes[selectors[c] as usize][category as usize];
                w.put(code, u32::from(len));
                if (1..16).contains(&category) {
                    let extra = if diff > 0 { diff } else { diff - 1 } as u32;
                    w.put(extra & ((1 << category) - 1), category);
                }
            }
            w.flush();
            if interval > 0 {
                jpeg.extend([0xff, 0xd0 + ((interval - 1) % 8) as u8]);
            }
            jpeg.extend(&w.out);
        }
        jpeg.extend([0xff, EOI]);
        jpeg
    }

    #[test]
    fn fused_decoder_matches_jpeg_decoder_on_random_scans() {
        // Table 0: short codes; table 1: codes up to 16 bits (slow path).
        // Neither assigns an all-ones code (encoders never do; jpeg_decoder
        // rejects it).
        let short: Vec<u8> = vec![2, 2, 3, 3, 4, 4, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14];
        let long: Vec<u8> = vec![3, 3, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 16];
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut fast_paths = 0;
        for case in 0..140 {
            let predictor = (case % 7) as u8 + 1;
            let precision = 9 + (case % 8) as u8;
            let (width, rows) = (1 + (next() % 9) as usize, 1 + (next() % 3) as usize);
            let height = rows * (1 + (next() % 3) as usize) + (next() % rows as u64) as usize;
            let max = (1u32 << precision) - 1;
            let samples: Vec<u16> = (0..width * height * 3)
                .map(|_| match next() % 6 {
                    0 => 0,
                    1 => max as u16,
                    _ => (next() % u64::from(max + 1)) as u16,
                })
                .collect();
            let selectors = [(case % 2) as u8, ((case / 2) % 2) as u8, 1];
            let jpeg = encode(
                &samples,
                width,
                height,
                rows,
                precision,
                predictor,
                [&short, &long],
                selectors,
            );
            let oracle = decode_restart_scan_with(&jpeg, false).unwrap().unwrap();
            assert_eq!(oracle.pixels, samples, "encoder self-check, case {case}");
            let header_end = jpeg.windows(2).position(|m| m == [0xff, SOS]).unwrap() + 14;
            let mut header = jpeg[..header_end].to_vec();
            if let Some(dri) = header.windows(2).position(|m| m == [0xff, DRI]) {
                header.drain(dri..dri + 6);
            }
            fast_paths += usize::from(FastLossless::parse(&header, precision).is_some());
            let fast = decode_restart_scan_with(&jpeg, true).unwrap().unwrap();
            assert_eq!(fast.pixels, oracle.pixels, "case {case}");
        }
        assert_eq!(fast_paths, 140, "every case must take the fused decoder");
    }

    #[test]
    fn general_lossless_decoder_matches_the_per_interval_oracle() {
        for (case, (width, height, rows)) in
            [(9, 6, 2), (5, 7, 3), (16, 4, 1)].into_iter().enumerate()
        {
            let samples: Vec<u16> = (0..width * height * 3)
                .map(|i| ((i * 2654435761) % 4096) as u16)
                .collect();
            let jpeg = super::super::ljpeg::tests::encode(&samples, width, height, 3, 12, 1, rows);
            let oracle = decode_restart_scan_with(&jpeg, false).unwrap().unwrap();
            let mut general = vec![0u16; samples.len()];
            super::super::ljpeg::decode_into(
                &jpeg,
                &mut general,
                0,
                width * 3,
                width * 3,
                height,
                (width * 3, height),
            )
            .unwrap();
            assert_eq!(oracle.pixels, samples, "case {case}");
            assert_eq!(general, oracle.pixels, "case {case}");
        }
    }

    #[test]
    fn rejects_a_missing_restart_instead_of_returning_partial_samples() {
        let mut jpeg = two_row_scan();
        let bad = jpeg.len() - 4;
        jpeg[bad] = 0xd1;
        assert!(decode_restart_scan(&jpeg).is_err());
    }

    /// The decode before the in-house DNG decoder: rawloader, with the
    /// restart-interval LinearRaw strips through this module's decoder.
    fn rawloader_decode(path: &Path) -> Result<super::super::sensor::SensorImage, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        if let Some((offset, length)) =
            primary_linear_strip(&mut Cursor::new(&bytes[..])).map_err(|e| e.to_string())?
        {
            let jpeg = &bytes[offset as usize..(offset + length) as usize];
            if let Some(samples) = decode_restart_scan(jpeg).map_err(|e| e.to_string())? {
                let mut image = rawloader::decode_dummy(&mut Cursor::new(&bytes[..]))
                    .map_err(|e| e.to_string())?;
                image.data = rawloader::RawImageData::Integer(samples.pixels);
                return Ok(super::super::legacy::convert(image));
            }
        }
        rawloader::decode_file(path)
            .map(super::super::legacy::convert)
            .map_err(|e| e.to_string())
    }

    fn differences(
        a: &super::super::sensor::SensorImage,
        b: &super::super::sensor::SensorImage,
    ) -> Vec<String> {
        let bits4 = |v: [f32; 4]| v.map(f32::to_bits);
        let bitsm = |m: [[f32; 3]; 4]| m.map(|r| r.map(f32::to_bits));
        let mut d = Vec::new();
        let mut check = |name: &str, same: bool, detail: String| {
            if !same {
                d.push(format!("{name}: {detail}"));
            }
        };
        check(
            "make",
            a.make == b.make,
            format!("{:?} vs {:?}", a.make, b.make),
        );
        check(
            "model",
            a.model == b.model,
            format!("{:?} vs {:?}", a.model, b.model),
        );
        check(
            "dims",
            (a.width, a.height, a.cpp) == (b.width, b.height, b.cpp),
            format!(
                "{:?} vs {:?}",
                (a.width, a.height, a.cpp),
                (b.width, b.height, b.cpp)
            ),
        );
        check(
            "wb",
            bits4(a.wb_coeffs) == bits4(b.wb_coeffs),
            format!("{:?} vs {:?}", a.wb_coeffs, b.wb_coeffs),
        );
        check(
            "black",
            a.blacklevels == b.blacklevels,
            format!("{:?} vs {:?}", a.blacklevels, b.blacklevels),
        );
        check(
            "white",
            a.whitelevels == b.whitelevels,
            format!("{:?} vs {:?}", a.whitelevels, b.whitelevels),
        );
        check(
            "matrix",
            bitsm(a.xyz_to_cam) == bitsm(b.xyz_to_cam),
            format!("{:?} vs {:?}", a.xyz_to_cam, b.xyz_to_cam),
        );
        let tile = |c: &super::super::sensor::Cfa| {
            (
                c.width,
                c.height,
                (0..12)
                    .flat_map(|r| (0..12).map(move |x| (r, x)))
                    .map(|(r, x)| c.color_at(r, x))
                    .collect::<Vec<_>>(),
            )
        };
        check(
            "cfa",
            tile(&a.cfa) == tile(&b.cfa),
            format!(
                "{:?} vs {:?}",
                (a.cfa.width, a.cfa.height),
                (b.cfa.width, b.cfa.height)
            ),
        );
        check(
            "crops",
            a.crops == b.crops,
            format!("{:?} vs {:?}", a.crops, b.crops),
        );
        check(
            "orientation",
            a.orientation == b.orientation,
            format!("{:?} vs {:?}", a.orientation, b.orientation),
        );
        let first_diff = match (&a.data, &b.data) {
            (
                super::super::sensor::SensorData::Integer(x),
                super::super::sensor::SensorData::Integer(y),
            ) => {
                if x.len() != y.len() {
                    Some(format!("len {} vs {}", x.len(), y.len()))
                } else {
                    x.iter().zip(y).position(|(p, q)| p != q).map(|i| {
                        let n = x.iter().zip(y).filter(|(p, q)| p != q).count();
                        format!("{n} samples differ, first at {i}: {} vs {}", x[i], y[i])
                    })
                }
            }
            _ => Some("sample type differs".into()),
        };
        check("data", first_diff.is_none(), first_diff.unwrap_or_default());
        d
    }

    /// Parity of the in-house DNG decoder with the rawloader decode on the
    /// files listed (one path per line) in `AURASTITCH_RAW_PARITY_LIST`.
    /// Prints one line per file with both decode times.
    #[test]
    #[ignore = "needs local RAW files; set AURASTITCH_RAW_PARITY_LIST"]
    fn dng_decoder_matches_rawloader_on_listed_files() {
        let list = std::env::var("AURASTITCH_RAW_PARITY_LIST")
            .expect("AURASTITCH_RAW_PARITY_LIST is not set");
        let paths: Vec<String> = std::fs::read_to_string(list)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect();
        let (mut failures, mut t_old, mut t_new) = (0, 0.0f64, 0.0f64);
        for p in &paths {
            let path = Path::new(p);
            let t = std::time::Instant::now();
            let old = rawloader_decode(path);
            let old_s = t.elapsed().as_secs_f64();
            let t = std::time::Instant::now();
            let new = decode(path).map_err(|e| e.to_string());
            let new_s = t.elapsed().as_secs_f64();
            let old_meta = rawloader::decode_dummy(&mut Cursor::new(std::fs::read(path).unwrap()))
                .map(super::super::legacy::convert)
                .map_err(|e| e.to_string());
            let new_meta = super::super::decode_raw_metadata(path);
            // The general lossless decoder against the interval decoder on
            // real restart-interval strips.
            let bytes = std::fs::read(path).unwrap();
            if let Ok(Some((offset, length))) = primary_linear_strip(&mut Cursor::new(&bytes[..])) {
                let jpeg = &bytes[offset as usize..(offset + length) as usize];
                if let Ok(Some(samples)) = decode_restart_scan(jpeg) {
                    let (w, h) = (usize::from(samples.width) * 3, usize::from(samples.height));
                    let mut general = vec![0u16; w * h];
                    let t = std::time::Instant::now();
                    let r =
                        super::super::ljpeg::decode_into(jpeg, &mut general, 0, w, w, h, (w, h));
                    println!(
                        "ljpeg {:.3}s {:?} equal {}",
                        t.elapsed().as_secs_f64(),
                        r.err(),
                        general == samples.pixels
                    );
                    if general != samples.pixels {
                        failures += 1;
                    }
                }
            }
            let verdict = match (&old, &new) {
                (Ok(a), Ok(b)) => {
                    t_old += old_s;
                    t_new += new_s;
                    let mut d = differences(a, b);
                    if let (Ok(ma), Ok(mb)) = (&old_meta, &new_meta) {
                        d.extend(
                            differences(ma, mb)
                                .into_iter()
                                .filter(|x| !x.starts_with("data"))
                                .map(|x| format!("meta {x}")),
                        );
                    } else if old_meta.is_ok() != new_meta.is_ok() {
                        d.push(format!(
                            "meta ok {} vs {}",
                            old_meta.is_ok(),
                            new_meta.is_ok()
                        ));
                    }
                    if d.is_empty() {
                        "identical".to_string()
                    } else {
                        d.join("; ")
                    }
                }
                (Err(a), Err(b)) => format!("both fail ({a} | {b})"),
                (Err(a), Ok(_)) => format!("rawloader fails, new decodes ({a})"),
                (Ok(_), Err(b)) => format!("NEW FAILS ({b})"),
            };
            let ok = verdict == "identical"
                || verdict.starts_with("both fail")
                || verdict.starts_with("rawloader fails");
            failures += usize::from(!ok);
            println!(
                "{} old {:.3}s new {:.3}s {p}: {verdict}",
                if ok { "ok  " } else { "DIFF" },
                old_s,
                new_s
            );
        }
        println!(
            "total decode old {t_old:.2}s new {t_new:.2}s, {failures} differing of {}",
            paths.len()
        );
        assert_eq!(failures, 0);
    }
}
