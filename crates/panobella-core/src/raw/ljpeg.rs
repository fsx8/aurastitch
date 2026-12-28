//! Lossless JPEG (ITU T.81 process 14, SOF3) for DNG strips and tiles.
//!
//! Supports 1–4 interleaved components sampled 1x1, predictors 1–7, a point
//! transform, and row-aligned restart intervals. Conventions follow the DNG
//! specification and `jpeg_decoder` (the oracle in tests): the first sample
//! of the image and of each restart interval is predicted as
//! `1 << (P - Pt - 1)`, the first row of an interval from the left, the first
//! column from above; difference category 16 is 32768; samples wrap modulo
//! 2^16 and are shifted left by `Pt` on output.
//!
//! The frame's samples (`X * Nf` per row, component-interleaved) are written
//! into a caller window `width x height` at column `x0` of a row-major buffer
//! with `stride` samples per row. A frame narrower or shorter than the window
//! is an error; extra frame columns are decoded and dropped, extra rows are
//! not decoded.

const SOI: u8 = 0xd8;
const SOF3: u8 = 0xc3;
const DHT: u8 = 0xc4;
const DRI: u8 = 0xdd;
const SOS: u8 = 0xda;
const EOI: u8 = 0xd9;

const LUT_BITS: u32 = 10;

#[derive(Clone)]
struct Huffman {
    /// `(value, code length)` per `LUT_BITS`-bit prefix; length 0 when the
    /// code is longer.
    lut: Vec<(u8, u8)>,
    /// Per code length - 1: largest code (-1 when none) and value offset.
    maxcode: [i32; 16],
    delta: [i32; 16],
    values: Vec<u8>,
}

impl Huffman {
    fn new(counts: &[u8], values: &[u8]) -> Result<Self, String> {
        let total: usize = counts.iter().map(|&c| usize::from(c)).sum();
        if total > 256 || values.len() < total {
            return Err("ljpeg: malformed Huffman table".into());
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
                    if code >= 1 << len {
                        return Err("ljpeg: Huffman table overflows its code space".into());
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
        Ok(Self {
            lut,
            maxcode,
            delta,
            values: values[..total].to_vec(),
        })
    }
}

/// MSB-first bit reader over one entropy segment (no markers inside; FF 00
/// unstuffed), padded with zero bits past the end.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buffer: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            buffer: 0,
            count: 0,
        }
    }

    #[inline]
    fn refill(&mut self) {
        while self.count <= 56 {
            let byte = match self.data.get(self.pos) {
                Some(&0xff) => {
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
    fn category(&mut self, table: &Huffman) -> Result<u8, String> {
        if self.count < 16 {
            self.refill();
        }
        let (value, len) = table.lut[self.peek(LUT_BITS) as usize];
        if len > 0 {
            self.consume(u32::from(len));
            return Ok(value);
        }
        let bits = self.peek(16) as i32;
        for len in LUT_BITS + 1..=16 {
            let code = bits >> (16 - len);
            if code <= table.maxcode[len as usize - 1] {
                self.consume(len);
                let index = code + table.delta[len as usize - 1];
                return usize::try_from(index)
                    .ok()
                    .and_then(|i| table.values.get(i).copied())
                    .ok_or_else(|| "ljpeg: Huffman value out of range".to_string());
            }
        }
        Err("ljpeg: invalid Huffman code".into())
    }

    #[inline]
    fn difference(&mut self, table: &Huffman) -> Result<i32, String> {
        let category = self.category(table)?;
        Ok(match category {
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
            _ => return Err("ljpeg: difference category above 16".into()),
        })
    }
}

/// A parsed lossless frame and scan.
struct Frame<'a> {
    precision: u8,
    width: usize,
    height: usize,
    /// Huffman table per component, in scan (= output) order.
    tables: Vec<Huffman>,
    predictor: u8,
    point_transform: u8,
    restart: usize,
    entropy: &'a [u8],
}

fn word(data: &[u8], at: usize) -> Result<usize, String> {
    data.get(at..at + 2)
        .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
        .ok_or_else(|| "ljpeg: truncated header".to_string())
}

fn parse(jpeg: &[u8]) -> Result<Frame<'_>, String> {
    if jpeg.get(..2) != Some(&[0xff, SOI]) {
        return Err("ljpeg: missing SOI".into());
    }
    let mut tables: [Option<Huffman>; 4] = [None, None, None, None];
    let mut sof: Option<(u8, usize, usize, Vec<u8>)> = None;
    let mut restart = 0usize;
    let mut pos = 2;
    loop {
        // Fill bytes before a marker are legal.
        while jpeg.get(pos) == Some(&0xff) && jpeg.get(pos + 1) == Some(&0xff) {
            pos += 1;
        }
        if jpeg.get(pos) != Some(&0xff) {
            return Err("ljpeg: expected a marker".into());
        }
        let marker = *jpeg.get(pos + 1).ok_or("ljpeg: truncated marker")?;
        let len = word(jpeg, pos + 2)?;
        if len < 2 {
            return Err("ljpeg: invalid segment length".into());
        }
        let body = jpeg
            .get(pos + 4..pos + 2 + len)
            .ok_or("ljpeg: truncated segment")?;
        match marker {
            DHT => {
                let mut at = 0;
                while at < body.len() {
                    let class_id = body[at];
                    let counts = body.get(at + 1..at + 17).ok_or("ljpeg: truncated DHT")?;
                    let total: usize = counts.iter().map(|&c| usize::from(c)).sum();
                    let values = body
                        .get(at + 17..at + 17 + total)
                        .ok_or("ljpeg: truncated DHT")?;
                    let slot = tables
                        .get_mut(usize::from(class_id & 0x0f))
                        .ok_or("ljpeg: Huffman table id above 3")?;
                    *slot = Some(Huffman::new(counts, values)?);
                    at += 17 + total;
                }
            }
            SOF3 => {
                let precision = *body.first().ok_or("ljpeg: truncated SOF3")?;
                let height = word(body, 1)?;
                let width = word(body, 3)?;
                let nf = usize::from(*body.get(5).ok_or("ljpeg: truncated SOF3")?);
                if !(1..=4).contains(&nf) || body.len() < 6 + 3 * nf {
                    return Err(format!("ljpeg: {nf} components not supported"));
                }
                let mut ids = Vec::with_capacity(nf);
                for k in 0..nf {
                    if body[7 + 3 * k] != 0x11 {
                        return Err("ljpeg: subsampled components not supported".into());
                    }
                    ids.push(body[6 + 3 * k]);
                }
                if !(2..=16).contains(&precision) {
                    return Err(format!("ljpeg: precision {precision} not supported"));
                }
                sof = Some((precision, width, height, ids));
            }
            DRI => restart = word(body, 0)?,
            SOS => {
                let (precision, width, height, ids) = sof.ok_or("ljpeg: SOS before SOF3")?;
                let ns = usize::from(*body.first().ok_or("ljpeg: truncated SOS")?);
                if ns != ids.len() || body.len() < 1 + 2 * ns + 3 {
                    return Err("ljpeg: non-interleaved scans not supported".into());
                }
                let mut scan_tables = Vec::with_capacity(ns);
                for (k, &id) in ids.iter().enumerate() {
                    if body[1 + 2 * k] != id {
                        return Err("ljpeg: scan components out of frame order".into());
                    }
                    let table = tables
                        .get(usize::from(body[2 + 2 * k] >> 4))
                        .and_then(|t| t.clone())
                        .ok_or("ljpeg: missing Huffman table")?;
                    scan_tables.push(table);
                }
                let predictor = body[1 + 2 * ns];
                let point_transform = body[3 + 2 * ns] & 0x0f;
                if !(1..=7).contains(&predictor) {
                    return Err(format!("ljpeg: predictor {predictor} not supported"));
                }
                if point_transform >= precision {
                    return Err("ljpeg: point transform exceeds the precision".into());
                }
                return Ok(Frame {
                    precision,
                    width,
                    height,
                    tables: scan_tables,
                    predictor,
                    point_transform,
                    restart,
                    entropy: &jpeg[pos + 2 + len..],
                });
            }
            SOI | EOI => return Err("ljpeg: unexpected marker".into()),
            _ => {}
        }
        pos += 2 + len;
    }
}

/// Entropy segments between restart markers, up to EOI (or the end).
fn segments(entropy: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut scan = 0;
    while let Some(skip) = entropy[scan..].iter().position(|&b| b == 0xff) {
        let end = scan + skip;
        scan = end + 1;
        while entropy.get(scan) == Some(&0xff) {
            scan += 1;
        }
        let Some(&marker) = entropy.get(scan) else {
            break;
        };
        scan += 1;
        match marker {
            0 => continue,
            0xd0..=0xd7 => {
                out.push(&entropy[start..end]);
                start = scan;
            }
            _ => {
                out.push(&entropy[start..end]);
                return Ok(out);
            }
        }
    }
    out.push(&entropy[start..]);
    Ok(out)
}

/// Decodes one lossless JPEG into the `width x height` window at column
/// `x0` of `out` (`stride` samples per row). See the module docs.
///
/// `tile` is the full (unclipped) tile size in samples and rows: tiles at the
/// right and bottom edges are stored whole, so how frame rows map onto tile
/// rows follows from it and not from the clipped window.
pub(crate) fn decode_into(
    jpeg: &[u8],
    out: &mut [u16],
    x0: usize,
    stride: usize,
    width: usize,
    height: usize,
    tile: (usize, usize),
) -> Result<(), String> {
    let frame = parse(jpeg)?;
    let nc = frame.tables.len();
    let row_len = frame.width * nc;
    if height == 0 || width == 0 {
        return Ok(());
    }
    // A frame row either covers one window row (extra columns dropped) or,
    // as some DNG writers encode tiles, `wrap` whole window rows in order.
    // Rows per frame row for a `w x h` target, `None` if the frame is too small.
    let rows_per_frame_row = |w: usize, h: usize| {
        if row_len >= w && frame.height >= h {
            Some(1)
        } else if row_len > w && row_len % w == 0 && frame.height * (row_len / w) >= h {
            Some(row_len / w)
        } else {
            None
        }
    };
    // Edge tiles stored clipped (against the specification) match the window.
    let (row_width, wrap) = [(tile.0.max(width), tile.1.max(height)), (width, height)]
        .into_iter()
        .find_map(|(w, h)| rows_per_frame_row(w, h).map(|n| (w, n)))
        .ok_or_else(|| {
            format!(
                "ljpeg: frame {}x{} smaller than the {}x{} window",
                row_len, frame.height, width, height
            )
        })?;
    let frame_rows = height.div_ceil(wrap);
    if x0 + width > stride || (height - 1) * stride + x0 + width > out.len() {
        return Err("ljpeg: window outside the output buffer".into());
    }
    let rows_per_interval = if frame.restart == 0 {
        frame.height
    } else {
        if frame.restart % frame.width != 0 {
            return Err("ljpeg: restart intervals must hold whole rows".into());
        }
        frame.restart / frame.width
    };
    let segments = segments(frame.entropy)?;
    let first = 1i32 << (frame.precision - frame.point_transform - 1);
    let shift = frame.point_transform;
    let mut prev = vec![0u16; row_len];
    let mut cur = vec![0u16; row_len];
    let mut bits = Bits::new(&[]);
    for row in 0..frame_rows {
        let interval_row = row % rows_per_interval;
        if interval_row == 0 {
            let segment = segments
                .get(row / rows_per_interval)
                .ok_or("ljpeg: missing restart interval")?;
            bits = Bits::new(segment);
        }
        for col in 0..frame.width {
            for c in 0..nc {
                let i = col * nc + c;
                let diff = bits.difference(&frame.tables[c])?;
                let prediction = if interval_row == 0 {
                    if col == 0 {
                        first
                    } else {
                        i32::from(cur[i - nc])
                    }
                } else if col == 0 {
                    i32::from(prev[i])
                } else {
                    let (ra, rb, rc) = (
                        i32::from(cur[i - nc]),
                        i32::from(prev[i]),
                        i32::from(prev[i - nc]),
                    );
                    match frame.predictor {
                        1 => ra,
                        2 => rb,
                        3 => rc,
                        4 => ra + rb - rc,
                        5 => ra + ((rb - rc) >> 1),
                        6 => rb + ((ra - rc) >> 1),
                        _ => (ra + rb) >> 1,
                    }
                };
                cur[i] = (prediction + diff) as u16;
            }
        }
        for part in 0..wrap {
            let y = row * wrap + part;
            if y >= height {
                break;
            }
            let src = &cur[part * row_width..part * row_width + width];
            let dst = &mut out[y * stride + x0..y * stride + x0 + width];
            if shift == 0 {
                dst.copy_from_slice(src);
            } else {
                for (d, &s) in dst.iter_mut().zip(src) {
                    *d = s << shift;
                }
            }
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Canonical Huffman codes for the given lengths per category 0..=16.
    fn canonical(lengths: &[u8; 17]) -> (Vec<u8>, Vec<u8>, Vec<(u32, u8)>) {
        let mut counts = vec![0u8; 16];
        let mut order: Vec<(u8, u8)> = (0..17u8)
            .filter(|&v| lengths[v as usize] > 0)
            .map(|v| (lengths[v as usize], v))
            .collect();
        order.sort();
        let mut values = Vec::new();
        let mut codes = vec![(0u32, 0u8); 17];
        let (mut code, mut len) = (0u32, 1u8);
        for &(l, v) in &order {
            while len < l {
                code <<= 1;
                len += 1;
            }
            codes[v as usize] = (code, l);
            counts[l as usize - 1] += 1;
            values.push(v);
            code += 1;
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
            if len == 0 {
                return;
            }
            self.acc = (self.acc << len) | u64::from(value & ((1u32 << len) - 1));
            self.n += len;
            while self.n >= 8 {
                let b = (self.acc >> (self.n - 8)) as u8;
                self.out.push(b);
                if b == 0xff {
                    self.out.push(0);
                }
                self.n -= 8;
            }
        }
        fn flush(&mut self) {
            if self.n > 0 {
                let pad = 8 - self.n;
                self.put((1 << pad) - 1, pad);
            }
        }
    }

    /// Encodes `samples` (`height` rows of `width * nc` interleaved values)
    /// as a lossless JPEG with one shared table, `predictor`, optional
    /// row-aligned restart intervals of `restart_rows` rows.
    pub(crate) fn encode(
        samples: &[u16],
        width: usize,
        height: usize,
        nc: usize,
        precision: u8,
        predictor: u8,
        restart_rows: usize,
    ) -> Vec<u8> {
        let lengths = [2u8, 3, 3, 3, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 14];
        let (counts, values, codes) = canonical(&lengths);
        let mut j = vec![0xff, SOI];
        j.extend_from_slice(&[0xff, DHT]);
        j.extend_from_slice(&((2 + 17 + values.len()) as u16).to_be_bytes());
        j.push(0x00);
        j.extend_from_slice(&counts);
        j.extend_from_slice(&values);
        j.extend_from_slice(&[0xff, SOF3]);
        j.extend_from_slice(&((8 + 3 * nc) as u16).to_be_bytes());
        j.push(precision);
        j.extend_from_slice(&(height as u16).to_be_bytes());
        j.extend_from_slice(&(width as u16).to_be_bytes());
        j.push(nc as u8);
        for k in 0..nc {
            j.extend_from_slice(&[k as u8 + 1, 0x11, 0]);
        }
        if restart_rows > 0 {
            j.extend_from_slice(&[0xff, DRI, 0, 4]);
            j.extend_from_slice(&((restart_rows * width) as u16).to_be_bytes());
        }
        j.extend_from_slice(&[0xff, SOS]);
        j.extend_from_slice(&((6 + 2 * nc) as u16).to_be_bytes());
        j.push(nc as u8);
        for k in 0..nc {
            j.extend_from_slice(&[k as u8 + 1, 0x00]);
        }
        j.extend_from_slice(&[predictor, 0, 0]);
        let row_len = width * nc;
        let first = 1i32 << (precision - 1);
        let mut w = Writer {
            out: Vec::new(),
            acc: 0,
            n: 0,
        };
        let rows = if restart_rows == 0 {
            height
        } else {
            restart_rows
        };
        for row in 0..height {
            let ir = row % rows;
            if ir == 0 && row > 0 {
                w.flush();
                w.out
                    .extend_from_slice(&[0xff, 0xd0 + ((row / rows - 1) % 8) as u8]);
            }
            for col in 0..width {
                for c in 0..nc {
                    let i = row * row_len + col * nc + c;
                    let s = |r: usize, cc: usize| i32::from(samples[r * row_len + cc * nc + c]);
                    let pred = if ir == 0 {
                        if col == 0 {
                            first
                        } else {
                            s(row, col - 1)
                        }
                    } else if col == 0 {
                        s(row - 1, 0)
                    } else {
                        let (ra, rb, rc) = (s(row, col - 1), s(row - 1, col), s(row - 1, col - 1));
                        match predictor {
                            1 => ra,
                            2 => rb,
                            3 => rc,
                            4 => ra + rb - rc,
                            5 => ra + ((rb - rc) >> 1),
                            6 => rb + ((ra - rc) >> 1),
                            _ => (ra + rb) >> 1,
                        }
                    };
                    let diff = (i32::from(samples[i]) - pred).rem_euclid(65536);
                    let diff = if diff >= 32768 { diff - 65536 } else { diff };
                    let (cat, bits) = if diff == 0 {
                        (0, 0)
                    } else if diff == -32768 {
                        (16, 0)
                    } else {
                        let cat = 32 - diff.unsigned_abs().leading_zeros();
                        let bits = if diff < 0 { diff - 1 } else { diff } as u32;
                        (cat, bits)
                    };
                    let (code, len) = codes[cat as usize];
                    w.put(code, u32::from(len));
                    if (1..16).contains(&cat) {
                        w.put(bits, cat);
                    }
                }
            }
        }
        w.flush();
        j.extend_from_slice(&w.out);
        j.extend_from_slice(&[0xff, EOI]);
        j
    }

    fn noise(n: usize, seed: u64, max: u16) -> Vec<u16> {
        let mut s = seed;
        (0..n)
            .map(|i| {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                // Smooth-ish signal with noise, inside the precision.
                let base = i as u64 * 37 % u64::from(max);
                ((base + (s >> 60)) % (u64::from(max) + 1)) as u16
            })
            .collect()
    }

    #[test]
    fn round_trips_every_predictor_and_component_count() {
        for nc in 1..=4usize {
            for predictor in 1..=7u8 {
                let (w, h) = (13usize, 9usize);
                let samples = noise(w * h * nc, nc as u64 * 31 + predictor as u64, 4095);
                let jpeg = encode(&samples, w, h, nc, 12, predictor, 0);
                let mut out = vec![0u16; w * nc * h];
                decode_into(&jpeg, &mut out, 0, w * nc, w * nc, h, (w * nc, h)).unwrap();
                assert_eq!(out, samples, "nc {nc} predictor {predictor}");
            }
        }
    }

    #[test]
    fn round_trips_restart_intervals_and_matches_jpeg_decoder_without_them() {
        let (w, h, nc) = (16usize, 12usize, 3usize);
        let mut out = vec![0u16; w * nc * h];
        for precision in [12u8, 16] {
            let samples = noise(w * h * nc, 7, ((1u32 << precision) - 1) as u16);
            for restart_rows in [1, 3, 5] {
                let jpeg = encode(&samples, w, h, nc, precision, 1, restart_rows);
                decode_into(&jpeg, &mut out, 0, w * nc, w * nc, h, (w * nc, h)).unwrap();
                assert_eq!(out, samples, "precision {precision} restart {restart_rows}");
            }
            // `jpeg_decoder` is the oracle for single-interval scans only
            // (multi-interval scans: `dng_restart_jpeg`'s per-interval test).
            let jpeg = encode(&samples, w, h, nc, precision, 1, 0);
            decode_into(&jpeg, &mut out, 0, w * nc, w * nc, h, (w * nc, h)).unwrap();
            let bytes = jpeg_decoder::Decoder::new(&jpeg[..]).decode().unwrap();
            let oracle: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&b| u16::from_ne_bytes(b))
                .collect();
            assert_eq!(out, oracle, "precision {precision}");
        }
    }

    #[test]
    fn wraps_wide_frame_rows_onto_window_rows() {
        // A 2x8 window encoded as a 2-component 4-wide, 2-high frame: each
        // frame row holds two window rows.
        let samples: Vec<u16> = (0..16).map(|i| i * 100).collect();
        let jpeg = encode(&samples, 4, 2, 2, 12, 1, 0);
        let mut out = vec![0u16; 4 * 8];
        decode_into(&jpeg, &mut out, 0, 8, 4, 4, (4, 4)).unwrap();
        for y in 0..4 {
            assert_eq!(&out[y * 8..y * 8 + 4], &samples[y * 4..y * 4 + 4]);
        }
        assert!(decode_into(&jpeg, &mut out, 0, 8, 4, 5, (4, 5)).is_err());

        // The same tile clipped at the bottom and at the right edge: still two
        // tile rows per frame row, read from the start of each tile row.
        for (w, h) in [(4usize, 2usize), (4, 1), (3, 4), (2, 3)] {
            let mut out = vec![7u16; 8 * h];
            decode_into(&jpeg, &mut out, 0, 8, w, h, (4, 4)).unwrap();
            for y in 0..h {
                assert_eq!(
                    &out[y * 8..y * 8 + w],
                    &samples[y * 4..y * 4 + w],
                    "{w}x{h}"
                );
                assert_eq!(&out[y * 8 + w..y * 8 + 8], &vec![7u16; 8 - w][..]);
            }
        }
    }

    #[test]
    fn writes_a_window_and_drops_extra_columns() {
        let (w, h) = (10usize, 4usize);
        let samples = noise(w * 2 * h, 3, 1023);
        let jpeg = encode(&samples, w, h, 2, 10, 1, 0);
        // Window: 15 of 20 samples per row, 3 of 4 rows, at column 5 of a
        // 24-wide buffer.
        let mut out = vec![9u16; 24 * 3];
        decode_into(&jpeg, &mut out, 5, 24, 15, 3, (20, 4)).unwrap();
        for row in 0..3 {
            assert_eq!(&out[row * 24..row * 24 + 5], &[9; 5]);
            assert_eq!(
                &out[row * 24 + 5..row * 24 + 20],
                &samples[row * 20..row * 20 + 15]
            );
            assert_eq!(&out[row * 24 + 20..row * 24 + 24], &[9; 4]);
        }
        assert!(decode_into(&jpeg, &mut out, 0, 24, 21, 3, (21, 3)).is_err());
    }
}
