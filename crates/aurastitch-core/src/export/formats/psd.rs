//! Photoshop PSD / PSB writer.
//!
//! [`write_rgba8_psd_with_icc_and_xmp`] / [`write_rgba16_psd_with_icc_and_xmp`]
//! write one transparent layer ("Panorama") covering the canvas plus the
//! merged composite, so Photoshop opens the panorama with its transparency
//! intact; the layer's channels equal the composite's, so each channel is
//! compressed once and written twice. [`LayeredPsd`] builds a document with
//! one cropped layer per source image. RGB colour
//! mode, 8 or 16 bits per channel, PackBits (RLE) compression, optional ICC
//! profile (image resource 1039) and XMP packet (resource 1060).
//!
//! PSD caps each side at 30 000 px and the file near 2 GB; PSB (the "large
//! document format") lifts both. [`PsdVersion::for_image`] picks PSB when
//! the image would not fit a PSD.
//!
//! Layout follows the Adobe Photoshop File Formats Specification: header,
//! colour mode data (empty for RGB), image resources, layer and mask
//! information, image data. All integers are big-endian; PSB widens the
//! section lengths, the per-channel data lengths and the RLE row byte
//! counts from 32/16 to 64/32 bits.

use rayon::prelude::*;
use std::io::Write as _;

/// Container flavour: `Psd` (version 1) or `Psb` (version 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PsdVersion {
    Psd,
    Psb,
}

impl PsdVersion {
    /// Largest side a PSD may have.
    pub const PSD_MAX_SIDE: u32 = 30_000;
    /// Largest side a PSB may have.
    pub const PSB_MAX_SIDE: u32 = 300_000;
    /// Raw pixel bytes (all four channels) above which the PSD would pass
    /// 2^31 bytes: the pixels are stored twice (layer and composite) and
    /// PackBits can grow incompressible rows by 1/128.
    const PSD_MAX_PIXEL_BYTES: u64 = 1_000_000_000;

    /// PSD when the image fits one, otherwise PSB.
    pub fn for_image(w: u32, h: u32, bytes_per_sample: usize) -> Self {
        let pixel_bytes = u64::from(w) * u64::from(h) * 4 * bytes_per_sample as u64;
        if w > Self::PSD_MAX_SIDE
            || h > Self::PSD_MAX_SIDE
            || pixel_bytes > Self::PSD_MAX_PIXEL_BYTES
        {
            Self::Psb
        } else {
            Self::Psd
        }
    }

    fn number(self) -> u16 {
        match self {
            Self::Psd => 1,
            Self::Psb => 2,
        }
    }

    fn max_side(self) -> u32 {
        match self {
            Self::Psd => Self::PSD_MAX_SIDE,
            Self::Psb => Self::PSB_MAX_SIDE,
        }
    }

    /// Bytes of a section length or a channel data length.
    fn length_bytes(self) -> usize {
        match self {
            Self::Psd => 4,
            Self::Psb => 8,
        }
    }

    /// Bytes of one RLE row byte count.
    fn row_count_bytes(self) -> usize {
        match self {
            Self::Psd => 2,
            Self::Psb => 4,
        }
    }
}

/// Write an interleaved RGBA8 image as PSD/PSB.
pub fn write_rgba8_psd_with_icc_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgba: &[u8],
    icc_profile: Option<&[u8]>,
    xmp_packet: Option<&str>,
    version: PsdVersion,
) -> anyhow::Result<()> {
    write_flat(path, w, h, rgba, icc_profile, xmp_packet, version)
}

/// Write an interleaved RGBA16 image as PSD/PSB (16 bits per channel).
pub fn write_rgba16_psd_with_icc_and_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgba16: &[u16],
    icc_profile: Option<&[u8]>,
    xmp_packet: Option<&str>,
    version: PsdVersion,
) -> anyhow::Result<()> {
    write_flat(path, w, h, rgba16, icc_profile, xmp_packet, version)
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for u8 {}
    impl Sealed for u16 {}
}

/// A PSD channel sample: `u8` (8-bit document) or `u16` (16-bit).
pub trait PsdSample: sealed::Sealed + Copy + Default + PartialEq + Send + Sync {
    #[doc(hidden)]
    const BYTES: usize;
    #[doc(hidden)]
    const MAX: f32;
    #[doc(hidden)]
    fn put(self, out: &mut Vec<u8>);
    #[doc(hidden)]
    fn to_f32(self) -> f32;
    #[doc(hidden)]
    fn from_f32(v: f32) -> Self;
}

impl PsdSample for u8 {
    const BYTES: usize = 1;
    const MAX: f32 = 255.0;
    fn put(self, out: &mut Vec<u8>) {
        out.push(self);
    }
    fn to_f32(self) -> f32 {
        f32::from(self)
    }
    fn from_f32(v: f32) -> Self {
        v.round().clamp(0.0, 255.0) as u8
    }
}

impl PsdSample for u16 {
    const BYTES: usize = 2;
    const MAX: f32 = 65535.0;
    fn put(self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_be_bytes());
    }
    fn to_f32(self) -> f32 {
        f32::from(self)
    }
    fn from_f32(v: f32) -> Self {
        v.round().clamp(0.0, 65535.0) as u16
    }
}

/// One channel compressed row by row: the byte count of every row and the
/// concatenated PackBits rows. An empty layer has no rows.
struct Channel {
    row_counts: Vec<u32>,
    data: Vec<u8>,
}

impl Channel {
    /// Length of the channel's data inside a layer: compression tag, row
    /// byte counts, rows.
    fn layer_length(&self, version: PsdVersion) -> u64 {
        2 + (self.row_counts.len() * version.row_count_bytes()) as u64 + self.data.len() as u64
    }
}

/// PackBits: a control byte `n` in 0..=127 is followed by `n + 1` literal
/// bytes; `n` in -127..=-1 repeats the next byte `1 - n` times.
fn packbits(src: &[u8], out: &mut Vec<u8>) {
    let n = src.len();
    let mut i = 0;
    while i < n {
        let mut run = 1;
        while i + run < n && run < 128 && src[i + run] == src[i] {
            run += 1;
        }
        if run >= 2 {
            out.push((1 - run as i32) as i8 as u8);
            out.push(src[i]);
            i += run;
            continue;
        }
        // Literal span: up to 128 bytes, ending before a run of three.
        let start = i;
        i += 1;
        while i < n && i - start < 128 {
            if i + 2 < n && src[i] == src[i + 1] && src[i] == src[i + 2] {
                break;
            }
            i += 1;
        }
        out.push((i - start - 1) as u8);
        out.extend_from_slice(&src[start..i]);
    }
}

/// A rectangle of the canvas, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rect {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

impl Rect {
    fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// Compress channel `c` of the `rect` of an interleaved four-channel image
/// that is `stride` pixels wide.
fn compress_channel<S: PsdSample>(pixels: &[S], stride: usize, rect: Rect, c: usize) -> Channel {
    const ROWS: usize = 64;
    let (x0, w, h) = (
        rect.left as usize,
        rect.width as usize,
        rect.height as usize,
    );
    let parts: Vec<(Vec<u32>, Vec<u8>)> = (0..h.div_ceil(ROWS))
        .into_par_iter()
        .map(|block| {
            let rows = block * ROWS..((block + 1) * ROWS).min(h);
            let mut counts = Vec::with_capacity(rows.len());
            let mut data = Vec::new();
            let mut raw = Vec::with_capacity(w * S::BYTES);
            for y in rows {
                let row = (rect.top as usize + y) * stride + x0;
                raw.clear();
                for x in 0..w {
                    pixels[(row + x) * 4 + c].put(&mut raw);
                }
                let before = data.len();
                packbits(&raw, &mut data);
                counts.push((data.len() - before) as u32);
            }
            (counts, data)
        })
        .collect();
    let mut channel = Channel {
        row_counts: Vec::with_capacity(h),
        data: Vec::with_capacity(parts.iter().map(|(_, d)| d.len()).sum()),
    };
    for (counts, data) in parts {
        channel.row_counts.extend(counts);
        channel.data.extend(data);
    }
    channel
}

/// Channels R, G, B, A of `rect`.
fn compress_rgba<S: PsdSample>(pixels: &[S], stride: usize, rect: Rect) -> Vec<Channel> {
    (0..4)
        .into_par_iter()
        .map(|c| compress_channel(pixels, stride, rect, c))
        .collect()
}

fn put_length(out: &mut Vec<u8>, version: PsdVersion, value: u64) {
    match version {
        PsdVersion::Psd => out.extend_from_slice(&(value as u32).to_be_bytes()),
        PsdVersion::Psb => out.extend_from_slice(&value.to_be_bytes()),
    }
}

fn put_row_counts(out: &mut Vec<u8>, version: PsdVersion, counts: &[u32]) {
    for &count in counts {
        match version {
            PsdVersion::Psd => out.extend_from_slice(&(count as u16).to_be_bytes()),
            PsdVersion::Psb => out.extend_from_slice(&count.to_be_bytes()),
        }
    }
}

/// One image resource block: `8BIM`, id, empty Pascal name, data padded to
/// an even length.
fn put_resource(out: &mut Vec<u8>, id: u16, data: &[u8]) {
    out.extend_from_slice(b"8BIM");
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

/// Check the canvas against the container's limits and the buffer length.
fn check_canvas(
    w: u32,
    h: u32,
    len: usize,
    bytes_per_sample: usize,
    version: PsdVersion,
) -> anyhow::Result<()> {
    anyhow::ensure!(w > 0 && h > 0, "psd: empty image {w}x{h}");
    anyhow::ensure!(
        (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            == Some(len),
        "psd: rgba buffer length mismatch for {w}x{h}"
    );
    anyhow::ensure!(
        w <= version.max_side() && h <= version.max_side(),
        "psd: {w}x{h} exceeds the {} px side limit of {:?} (use PSB)",
        version.max_side(),
        version
    );
    if version == PsdVersion::Psd {
        anyhow::ensure!(
            u64::from(w) * u64::from(h) * 4 * bytes_per_sample as u64
                <= PsdVersion::PSD_MAX_PIXEL_BYTES,
            "psd: {w}x{h} at {} bits does not fit a PSD file (use PSB)",
            8 * bytes_per_sample
        );
    }
    Ok(())
}

fn write_flat<S: PsdSample>(
    path: &std::path::Path,
    w: u32,
    h: u32,
    pixels: &[S],
    icc_profile: Option<&[u8]>,
    xmp_packet: Option<&str>,
    version: PsdVersion,
) -> anyhow::Result<()> {
    check_canvas(w, h, pixels.len(), S::BYTES, version)?;
    let full = Rect {
        left: 0,
        top: 0,
        width: w,
        height: h,
    };
    let channels = compress_rgba(pixels, w as usize, full);
    // The layer's channels equal the composite's: compressed once.
    let layer = LayerView {
        name: "Panorama",
        rect: full,
        channels: [&channels[0], &channels[1], &channels[2], &channels[3]],
    };
    let doc = Document {
        w,
        h,
        bytes_per_sample: S::BYTES,
        icc_profile,
        xmp_packet,
        version,
    };
    doc.write(path, &[layer], &channels)
}

/// A Photoshop document built layer by layer: every layer is cropped to its
/// non-transparent pixels and compressed as it is added, and the composite
/// (what flattened readers show) accumulates with the straight-alpha "over"
/// operator on the encoded samples — Photoshop's own default blending.
/// Layers stack in the order they are added (the first is the bottom).
pub struct LayeredPsd<S: PsdSample> {
    w: u32,
    h: u32,
    composite: Vec<S>,
    layers: Vec<OwnedLayer>,
}

struct OwnedLayer {
    name: String,
    rect: Rect,
    channels: Vec<Channel>,
}

impl<S: PsdSample> LayeredPsd<S> {
    /// An empty, fully transparent `w` x `h` document.
    pub fn new(w: u32, h: u32) -> anyhow::Result<Self> {
        anyhow::ensure!(w > 0 && h > 0, "psd: empty image {w}x{h}");
        let n = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| anyhow::anyhow!("psd: {w}x{h} canvas is too large"))?;
        Ok(Self {
            w,
            h,
            composite: vec![S::default(); n],
            layers: Vec::new(),
        })
    }

    /// Add a full-canvas interleaved RGBA layer (straight alpha) on top.
    pub fn add_layer(&mut self, name: &str, rgba: &[S]) -> anyhow::Result<()> {
        let (w, h) = (self.w as usize, self.h as usize);
        anyhow::ensure!(
            rgba.len() == self.composite.len(),
            "psd: layer '{name}' buffer length mismatch for {w}x{h}"
        );
        let rect = alpha_bounds(rgba, w, h);
        let channels = if rect.is_empty() {
            (0..4)
                .map(|_| Channel {
                    row_counts: Vec::new(),
                    data: Vec::new(),
                })
                .collect()
        } else {
            compress_rgba(rgba, w, rect)
        };
        if !rect.is_empty() {
            let (x0, x1) = (rect.left as usize, (rect.left + rect.width) as usize);
            let y0 = rect.top as usize;
            self.composite
                .par_chunks_mut(w * 4)
                .skip(y0)
                .take(rect.height as usize)
                .enumerate()
                .for_each(|(dy, dst_row)| {
                    let src_row = &rgba[(y0 + dy) * w * 4..(y0 + dy + 1) * w * 4];
                    for x in x0..x1 {
                        let p = x * 4;
                        over(&mut dst_row[p..p + 4], &src_row[p..p + 4]);
                    }
                });
        }
        self.layers.push(OwnedLayer {
            name: name.to_string(),
            rect,
            channels,
        });
        Ok(())
    }

    /// Number of layers added so far.
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// The interleaved RGBA composite of the layers added so far.
    pub fn composite(&self) -> &[S] {
        &self.composite
    }

    /// Write the document. Fails when it does not fit the container.
    pub fn write(
        &self,
        path: &std::path::Path,
        icc_profile: Option<&[u8]>,
        xmp_packet: Option<&str>,
        version: PsdVersion,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(!self.layers.is_empty(), "psd: document has no layers");
        check_canvas(self.w, self.h, self.composite.len(), S::BYTES, version)?;
        let full = Rect {
            left: 0,
            top: 0,
            width: self.w,
            height: self.h,
        };
        let merged = compress_rgba(&self.composite, self.w as usize, full);
        let views: Vec<LayerView<'_>> = self
            .layers
            .iter()
            .map(|l| LayerView {
                name: &l.name,
                rect: l.rect,
                channels: [
                    &l.channels[0],
                    &l.channels[1],
                    &l.channels[2],
                    &l.channels[3],
                ],
            })
            .collect();
        let doc = Document {
            w: self.w,
            h: self.h,
            bytes_per_sample: S::BYTES,
            icc_profile,
            xmp_packet,
            version,
        };
        doc.write(path, &views, &merged)
    }
}

/// Straight-alpha "over": `src` on top of `dst`, in place.
fn over<S: PsdSample>(dst: &mut [S], src: &[S]) {
    let sa = src[3].to_f32() / S::MAX;
    if sa <= 0.0 {
        return;
    }
    if sa >= 1.0 {
        dst.copy_from_slice(src);
        return;
    }
    let da = dst[3].to_f32() / S::MAX;
    let keep = da * (1.0 - sa);
    let oa = sa + keep;
    for c in 0..3 {
        dst[c] = S::from_f32((src[c].to_f32() * sa + dst[c].to_f32() * keep) / oa);
    }
    dst[3] = S::from_f32(oa * S::MAX);
}

/// Bounding box of the pixels whose alpha is not zero (empty when none).
fn alpha_bounds<S: PsdSample>(rgba: &[S], w: usize, h: usize) -> Rect {
    let rows: Vec<Option<(usize, usize)>> = rgba
        .par_chunks(w * 4)
        .map(|row| {
            let first = (0..w).find(|&x| row[x * 4 + 3] != S::default())?;
            let last = (0..w).rev().find(|&x| row[x * 4 + 3] != S::default())?;
            Some((first, last))
        })
        .collect();
    let mut bounds: Option<(usize, usize, usize, usize)> = None;
    for (y, span) in rows.iter().enumerate().take(h) {
        if let Some((x0, x1)) = *span {
            bounds = Some(match bounds {
                None => (x0, x1, y, y),
                Some((a, b, top, _)) => (a.min(x0), b.max(x1), top, y),
            });
        }
    }
    match bounds {
        None => Rect {
            left: 0,
            top: 0,
            width: 0,
            height: 0,
        },
        Some((x0, x1, y0, y1)) => Rect {
            left: x0 as u32,
            top: y0 as u32,
            width: (x1 - x0 + 1) as u32,
            height: (y1 - y0 + 1) as u32,
        },
    }
}

/// A layer as the writer sees it: name, rectangle, channels R, G, B, A.
struct LayerView<'a> {
    name: &'a str,
    rect: Rect,
    channels: [&'a Channel; 4],
}

/// Channel order inside a layer record: transparency first, as Photoshop
/// writes it (id, index into R, G, B, A).
const LAYER_CHANNELS: [(i16, usize); 4] = [(-1, 3), (0, 0), (1, 1), (2, 2)];

/// The Pascal-string layer name: ASCII (others become `?`), at most 255
/// bytes, padded so that length byte plus name is a multiple of 4. The full
/// name also goes in a `luni` (Unicode name) block.
fn pascal_name(name: &str) -> Vec<u8> {
    let bytes: Vec<u8> = name
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c as u8
            } else {
                b'?'
            }
        })
        .take(255)
        .collect();
    let mut out = vec![bytes.len() as u8];
    out.extend_from_slice(&bytes);
    out.resize(out.len().div_ceil(4) * 4, 0);
    out
}

/// Additional layer information block `luni`: the name as UTF-16.
fn unicode_name_block(name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut data = (units.len() as u32).to_be_bytes().to_vec();
    for u in &units {
        data.extend_from_slice(&u.to_be_bytes());
    }
    data.resize(data.len().div_ceil(4) * 4, 0);
    let mut out = b"8BIMluni".to_vec();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(&data);
    out
}

struct Document<'a> {
    w: u32,
    h: u32,
    bytes_per_sample: usize,
    icc_profile: Option<&'a [u8]>,
    xmp_packet: Option<&'a str>,
    version: PsdVersion,
}

impl Document<'_> {
    /// Largest file Photoshop opens as a PSD.
    const PSD_MAX_FILE: u64 = (1 << 31) - 1;

    fn write(
        &self,
        path: &std::path::Path,
        layers: &[LayerView<'_>],
        merged: &[Channel],
    ) -> anyhow::Result<()> {
        let version = self.version;
        let mut head = Vec::new();
        // File header.
        head.extend_from_slice(b"8BPS");
        head.extend_from_slice(&version.number().to_be_bytes());
        head.extend_from_slice(&[0; 6]);
        head.extend_from_slice(&4u16.to_be_bytes());
        head.extend_from_slice(&self.h.to_be_bytes());
        head.extend_from_slice(&self.w.to_be_bytes());
        head.extend_from_slice(&((8 * self.bytes_per_sample) as u16).to_be_bytes());
        head.extend_from_slice(&3u16.to_be_bytes()); // RGB colour mode
        head.extend_from_slice(&0u32.to_be_bytes()); // no colour mode data
        let mut resources = Vec::new();
        if let Some(icc) = self.icc_profile {
            put_resource(&mut resources, 1039, icc);
        }
        if let Some(xmp) = self.xmp_packet {
            put_resource(&mut resources, 1060, xmp.as_bytes());
        }
        head.extend_from_slice(&(resources.len() as u32).to_be_bytes());
        head.extend_from_slice(&resources);

        // Layer records, bottom layer first.
        let mut records = Vec::new();
        for layer in layers {
            let r = layer.rect;
            for v in [r.top, r.left, r.top + r.height, r.left + r.width] {
                records.extend_from_slice(&(v as i32).to_be_bytes());
            }
            records.extend_from_slice(&(LAYER_CHANNELS.len() as u16).to_be_bytes());
            for (id, c) in LAYER_CHANNELS {
                records.extend_from_slice(&id.to_be_bytes());
                put_length(
                    &mut records,
                    version,
                    layer.channels[c].layer_length(version),
                );
            }
            records.extend_from_slice(b"8BIMnorm");
            records.extend_from_slice(&[255, 0, 0, 0]); // opacity, clipping, flags, filler
            let name = pascal_name(layer.name);
            let unicode = unicode_name_block(layer.name);
            let extra = 4 + 4 + name.len() + unicode.len();
            records.extend_from_slice(&(extra as u32).to_be_bytes());
            records.extend_from_slice(&0u32.to_be_bytes()); // layer mask data
            records.extend_from_slice(&0u32.to_be_bytes()); // blending ranges
            records.extend_from_slice(&name);
            records.extend_from_slice(&unicode);
        }

        // Layer info: count (negative: the composite's first alpha channel
        // is its transparency), the records, the channel data, padded to 4.
        let channel_bytes: u64 = layers
            .iter()
            .flat_map(|l| l.channels.iter())
            .map(|c| c.layer_length(version))
            .sum();
        let layer_info_raw = 2 + records.len() as u64 + channel_bytes;
        let layer_info_len = layer_info_raw.div_ceil(4) * 4;
        let section_len = version.length_bytes() as u64 + layer_info_len + 4;
        let merged_len = 2 + merged
            .iter()
            .map(|c| (c.row_counts.len() * version.row_count_bytes()) as u64 + c.data.len() as u64)
            .sum::<u64>();
        let file_len = head.len() as u64 + version.length_bytes() as u64 + section_len + merged_len;
        if version == PsdVersion::Psd {
            anyhow::ensure!(
                file_len <= Self::PSD_MAX_FILE,
                "psd: the document needs {file_len} bytes, past the 2 GB PSD limit (use PSB)"
            );
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let file = std::fs::File::create(path)?;
        let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
        out.write_all(&head)?;
        let mut buf = Vec::new();
        put_length(&mut buf, version, section_len);
        put_length(&mut buf, version, layer_info_len);
        buf.extend_from_slice(&(-(layers.len() as i16)).to_be_bytes());
        out.write_all(&buf)?;
        out.write_all(&records)?;
        for layer in layers {
            for (_, c) in LAYER_CHANNELS {
                let channel = layer.channels[c];
                buf.clear();
                if channel.row_counts.is_empty() {
                    // Empty layer: raw compression, no pixels.
                    buf.extend_from_slice(&0u16.to_be_bytes());
                } else {
                    buf.extend_from_slice(&1u16.to_be_bytes());
                    put_row_counts(&mut buf, version, &channel.row_counts);
                }
                out.write_all(&buf)?;
                out.write_all(&channel.data)?;
            }
        }
        out.write_all(&vec![0u8; (layer_info_len - layer_info_raw) as usize])?;
        out.write_all(&0u32.to_be_bytes())?; // global layer mask info

        // Merged image data: one compression tag, every channel's row
        // counts, then the channels in R, G, B, A order.
        buf.clear();
        buf.extend_from_slice(&1u16.to_be_bytes());
        for channel in merged {
            put_row_counts(&mut buf, version, &channel.row_counts);
        }
        out.write_all(&buf)?;
        for channel in merged {
            out.write_all(&channel.data)?;
        }
        out.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unpackbits(src: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < src.len() {
            let n = src[i] as i8;
            i += 1;
            if n >= 0 {
                let len = n as usize + 1;
                out.extend_from_slice(&src[i..i + len]);
                i += len;
            } else if n != -128 {
                out.extend(std::iter::repeat_n(src[i], (1 - i32::from(n)) as usize));
                i += 1;
            }
        }
        out
    }

    struct Reader<'a> {
        bytes: &'a [u8],
        at: usize,
    }

    impl<'a> Reader<'a> {
        fn take(&mut self, n: usize) -> &'a [u8] {
            let s = &self.bytes[self.at..self.at + n];
            self.at += n;
            s
        }
        fn u16(&mut self) -> u16 {
            u16::from_be_bytes(self.take(2).try_into().unwrap())
        }
        fn u32(&mut self) -> u32 {
            u32::from_be_bytes(self.take(4).try_into().unwrap())
        }
        fn len(&mut self, version: u16) -> u64 {
            if version == 2 {
                u64::from_be_bytes(self.take(8).try_into().unwrap())
            } else {
                u64::from(self.u32())
            }
        }
        fn count(&mut self, version: u16) -> usize {
            if version == 2 {
                self.u32() as usize
            } else {
                self.u16() as usize
            }
        }
    }

    struct ParsedLayer {
        name: Vec<u8>,
        unicode: String,
        /// top, left, bottom, right
        bounds: [i32; 4],
        /// Channels by id, raw big-endian rows of the layer rectangle.
        channels: Vec<(i16, Vec<u8>)>,
    }

    impl ParsedLayer {
        fn channel(&self, id: i16) -> &[u8] {
            &self.channels.iter().find(|(c, _)| *c == id).unwrap().1
        }
    }

    struct Parsed {
        version: u16,
        w: usize,
        h: usize,
        depth: u16,
        resources: Vec<(u16, Vec<u8>)>,
        /// Bottom layer first.
        layers: Vec<ParsedLayer>,
        /// Composite channels R, G, B, A.
        merged: Vec<Vec<u8>>,
        file_len: usize,
        layer_section_end: usize,
    }

    /// A strict reader for exactly what the writer emits, checking every
    /// declared length against the bytes that follow.
    fn parse(bytes: &[u8]) -> Parsed {
        let mut r = Reader { bytes, at: 0 };
        assert_eq!(r.take(4), b"8BPS");
        let version = r.u16();
        assert_eq!(r.take(6), &[0; 6]);
        let channels = r.u16();
        assert_eq!(channels, 4);
        let h = r.u32() as usize;
        let w = r.u32() as usize;
        let depth = r.u16();
        let bps = usize::from(depth / 8);
        assert_eq!(r.u16(), 3, "RGB mode");
        assert_eq!(r.u32(), 0, "colour mode data");
        let resources_len = r.u32() as usize;
        let resources_end = r.at + resources_len;
        let mut resources = Vec::new();
        while r.at < resources_end {
            assert_eq!(r.take(4), b"8BIM");
            let id = r.u16();
            assert_eq!(r.take(2), &[0, 0]);
            let size = r.u32() as usize;
            resources.push((id, r.take(size).to_vec()));
            if size % 2 == 1 {
                r.take(1);
            }
        }
        assert_eq!(r.at, resources_end);
        let section_len = r.len(version) as usize;
        let section_end = r.at + section_len;
        let info_len = r.len(version) as usize;
        let info_end = r.at + info_len;
        assert_eq!(info_len % 4, 0);
        let count = r.u16() as i16;
        assert!(count < 0, "transparency flag");
        let mut records = Vec::new();
        for _ in 0..-count {
            let mut bounds = [0i32; 4];
            for b in &mut bounds {
                *b = r.u32() as i32;
            }
            let n = r.u16() as usize;
            let mut declared = Vec::new();
            for _ in 0..n {
                let id = r.u16() as i16;
                declared.push((id, r.len(version) as usize));
            }
            assert_eq!(r.take(8), b"8BIMnorm");
            assert_eq!(r.take(4), &[255, 0, 0, 0]);
            let extra = r.u32() as usize;
            let extra_end = r.at + extra;
            assert_eq!(r.u32(), 0);
            assert_eq!(r.u32(), 0);
            let name_start = r.at;
            let name_len = r.take(1)[0] as usize;
            let name = r.take(name_len).to_vec();
            r.at = name_start + (1 + name_len).div_ceil(4) * 4;
            assert_eq!(r.take(8), b"8BIMluni");
            let luni_len = r.u32() as usize;
            let luni_end = r.at + luni_len;
            assert_eq!(luni_len % 4, 0);
            let units: Vec<u16> = (0..r.u32()).map(|_| r.u16()).collect();
            r.at = luni_end;
            assert_eq!(r.at, extra_end, "extra data length");
            records.push((bounds, declared, name, String::from_utf16(&units).unwrap()));
        }
        let mut layers = Vec::new();
        for (bounds, declared, name, unicode) in records {
            let lh = (bounds[2] - bounds[0]) as usize;
            let row_bytes = (bounds[3] - bounds[1]) as usize * bps;
            let mut channels = Vec::new();
            for (id, length) in declared {
                let start = r.at;
                let mut raw = Vec::new();
                if r.u16() == 1 {
                    let counts: Vec<usize> = (0..lh).map(|_| r.count(version)).collect();
                    for count in counts {
                        let row = unpackbits(r.take(count));
                        assert_eq!(row.len(), row_bytes);
                        raw.extend(row);
                    }
                } else {
                    assert_eq!(lh * row_bytes, 0, "raw tag only for empty layers");
                }
                assert_eq!(r.at - start, length, "declared channel length");
                channels.push((id, raw));
            }
            let ids: Vec<i16> = channels.iter().map(|(id, _)| *id).collect();
            assert_eq!(ids, vec![-1, 0, 1, 2]);
            layers.push(ParsedLayer {
                name,
                unicode,
                bounds,
                channels,
            });
        }
        assert!(r.at <= info_end && info_end - r.at < 4);
        r.at = info_end;
        assert_eq!(r.u32(), 0, "global layer mask");
        assert_eq!(r.at, section_end);
        assert_eq!(r.u16(), 1, "RLE composite");
        let counts: Vec<usize> = (0..4 * h).map(|_| r.count(version)).collect();
        let mut merged = Vec::new();
        for c in 0..4 {
            let mut raw = Vec::new();
            for &count in &counts[c * h..(c + 1) * h] {
                let row = unpackbits(r.take(count));
                assert_eq!(row.len(), w * bps);
                raw.extend(row);
            }
            merged.push(raw);
        }
        assert_eq!(r.at, bytes.len(), "trailing bytes");
        Parsed {
            version,
            w,
            h,
            depth,
            resources,
            layers,
            merged,
            file_len: bytes.len(),
            layer_section_end: section_end,
        }
    }

    fn sample_rgba8(w: usize, h: usize) -> Vec<u8> {
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) * 4;
                // Flat runs, gradients and noise-like literals per row.
                px[p] = if x < w / 3 { 200 } else { (x * 7 + y) as u8 };
                px[p + 1] = ((x ^ y) * 13) as u8;
                px[p + 2] = (y * 3) as u8;
                px[p + 3] = if x % 17 == 0 { 0 } else { 255 };
            }
        }
        px
    }

    fn planar8(px: &[u8], c: usize) -> Vec<u8> {
        px.iter().skip(c).step_by(4).copied().collect()
    }

    #[test]
    fn packbits_round_trips_runs_literals_and_long_spans() {
        let mut cases: Vec<Vec<u8>> = vec![
            vec![],
            vec![7],
            vec![1, 1],
            vec![1, 2],
            vec![5; 300],
            (0..=255u8).cycle().take(700).collect(),
        ];
        let mut mixed = Vec::new();
        for k in 0..50u8 {
            mixed.extend(std::iter::repeat_n(k, (k % 5) as usize + 1));
            mixed.extend([k, k.wrapping_mul(3), k.wrapping_add(9)]);
        }
        cases.push(mixed);
        for case in cases {
            let mut packed = Vec::new();
            packbits(&case, &mut packed);
            assert_eq!(unpackbits(&packed), case);
            // Worst case growth: one control byte per 128 literals.
            assert!(packed.len() <= case.len() + case.len().div_ceil(128));
        }
    }

    #[test]
    fn psd8_layer_and_composite_hold_the_exact_channels() {
        let (w, h) = (301, 47);
        let px = sample_rgba8(w, h);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pano.psd");
        let icc = b"fake-icc-profile-odd";
        let xmp = "<x:xmpmeta/>";
        write_rgba8_psd_with_icc_and_xmp(
            &path,
            w as u32,
            h as u32,
            &px,
            Some(icc),
            Some(xmp),
            PsdVersion::Psd,
        )
        .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let parsed = parse(&bytes);
        assert_eq!(
            (parsed.version, parsed.w, parsed.h, parsed.depth),
            (1, w, h, 8)
        );
        assert_eq!(
            parsed.resources,
            vec![(1039, icc.to_vec()), (1060, xmp.as_bytes().to_vec())]
        );
        assert_eq!(parsed.layers.len(), 1);
        let layer = &parsed.layers[0];
        assert_eq!(layer.name, b"Panorama");
        assert_eq!(layer.unicode, "Panorama");
        assert_eq!(layer.bounds, [0, 0, h as i32, w as i32]);
        for (id, raw) in &layer.channels {
            let c = if *id < 0 { 3 } else { *id as usize };
            assert_eq!(raw, &planar8(&px, c), "layer channel {id}");
        }
        for (c, raw) in parsed.merged.iter().enumerate() {
            assert_eq!(raw, &planar8(&px, c), "composite channel {c}");
        }
        assert!(parsed.layer_section_end < parsed.file_len);
    }

    #[test]
    fn psb16_widens_lengths_and_stores_big_endian_samples() {
        let (w, h) = (129, 33);
        let px8 = sample_rgba8(w, h);
        let px: Vec<u16> = px8
            .iter()
            .enumerate()
            .map(|(i, &v)| u16::from(v) * 256 + (i % 3) as u16)
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pano.psb");
        write_rgba16_psd_with_icc_and_xmp(
            &path,
            w as u32,
            h as u32,
            &px,
            None,
            None,
            PsdVersion::Psb,
        )
        .unwrap();
        let parsed = parse(&std::fs::read(&path).unwrap());
        assert_eq!((parsed.version, parsed.depth), (2, 16));
        assert!(parsed.resources.is_empty());
        let planar16 = |c: usize| -> Vec<u8> {
            px.iter()
                .skip(c)
                .step_by(4)
                .flat_map(|v| v.to_be_bytes())
                .collect()
        };
        for (c, raw) in parsed.merged.iter().enumerate() {
            assert_eq!(raw, &planar16(c));
        }
        assert_eq!(parsed.layers[0].channel(-1), planar16(3).as_slice());
    }

    /// A `w` x `h` RGBA8 canvas holding `color` inside `[x0, x1) x [y0, y1)`.
    fn rect_layer8(w: usize, h: usize, r: [usize; 4], color: [u8; 4]) -> Vec<u8> {
        let mut px = vec![0u8; w * h * 4];
        for y in r[2]..r[3] {
            for x in r[0]..r[1] {
                px[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&color);
            }
        }
        px
    }

    #[test]
    fn layered_psd_crops_layers_names_them_and_composites_over() {
        let (w, h) = (40usize, 20usize);
        let red = rect_layer8(w, h, [2, 20, 3, 15], [255, 0, 0, 255]);
        let mut blue = rect_layer8(w, h, [10, 35, 5, 18], [0, 0, 255, 128]);
        // A gradient inside the blue layer, so the crop offsets matter.
        for y in 5..18 {
            for x in 10..35 {
                blue[(y * w + x) * 4 + 1] = (x * 7 + y) as u8;
            }
        }
        let empty = vec![0u8; w * h * 4];
        let mut doc = LayeredPsd::<u8>::new(w as u32, h as u32).unwrap();
        doc.add_layer("img 0", &red).unwrap();
        doc.add_layer("img 1", &blue).unwrap();
        doc.add_layer("off canvas", &empty).unwrap();
        doc.add_layer("Fl\u{e4}che \u{2600}", &red).unwrap();
        assert_eq!(doc.layer_count(), 4);
        assert!(doc.add_layer("short", &red[..8]).is_err());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layers.psd");
        doc.write(&path, None, Some("<x/>"), PsdVersion::Psd)
            .unwrap();
        let parsed = parse(&std::fs::read(&path).unwrap());
        assert_eq!(parsed.layers.len(), 4);

        let l = &parsed.layers;
        assert_eq!(l[0].bounds, [3, 2, 15, 20]);
        assert_eq!(l[1].bounds, [5, 10, 18, 35]);
        assert_eq!(l[2].bounds, [0, 0, 0, 0]);
        assert!(l[2].channels.iter().all(|(_, raw)| raw.is_empty()));
        assert_eq!(l[0].name, b"img 0");
        assert_eq!(l[3].name, b"Fl?che ?");
        assert_eq!(l[3].unicode, "Fl\u{e4}che \u{2600}");
        // Cropped channels hold exactly the layer's rectangle.
        let crop = |px: &[u8], c: usize, r: [usize; 4]| -> Vec<u8> {
            let mut out = Vec::new();
            for y in r[2]..r[3] {
                for x in r[0]..r[1] {
                    out.push(px[(y * w + x) * 4 + c]);
                }
            }
            out
        };
        for (id, c) in [(-1i16, 3usize), (0, 0), (1, 1), (2, 2)] {
            assert_eq!(l[1].channel(id), crop(&blue, c, [10, 35, 5, 18]).as_slice());
            assert_eq!(l[0].channel(id), crop(&red, c, [2, 20, 3, 15]).as_slice());
        }

        // Composite: written as accumulated, and equal to "over".
        for (c, raw) in parsed.merged.iter().enumerate() {
            assert_eq!(raw, &planar8(doc.composite(), c));
        }
        let px =
            |x: usize, y: usize| doc.composite()[(y * w + x) * 4..(y * w + x) * 4 + 4].to_vec();
        assert_eq!(px(0, 0), vec![0, 0, 0, 0]);
        // Blue alone (outside red): the layer pixel itself.
        assert_eq!(
            px(30, 16),
            blue[(16 * w + 30) * 4..(16 * w + 30) * 4 + 4].to_vec()
        );
        // The opaque top red layer covers the blue.
        assert_eq!(px(12, 8), vec![255, 0, 0, 255]);
    }

    #[test]
    fn over_blends_straight_alpha() {
        let mut dst = [255u8, 0, 0, 255];
        over(&mut dst, &[0, 0, 255, 128]);
        // 128/255 blue over opaque red stays opaque.
        assert_eq!(dst, [127, 0, 128, 255]);
        let mut dst = [0u8, 0, 0, 0];
        over(&mut dst, &[10, 20, 30, 40]);
        assert_eq!(dst, [10, 20, 30, 40]);
        let mut dst = [200u16, 300, 400, 32768];
        over(&mut dst, &[1000, 1000, 1000, 32768]);
        let sa = 32768.0 / 65535.0f32;
        let keep = sa * (1.0 - sa);
        assert_eq!(dst[3], ((sa + keep) * 65535.0).round() as u16);
        assert_eq!(
            dst[0],
            ((1000.0 * sa + 200.0 * keep) / (sa + keep)).round() as u16
        );
    }

    #[test]
    fn layered_psb16_round_trips_and_refuses_an_empty_document() {
        let (w, h) = (17usize, 9usize);
        let layer: Vec<u16> = rect_layer8(w, h, [3, 11, 2, 7], [40, 80, 120, 255])
            .iter()
            .map(|&v| u16::from(v) * 257)
            .collect();
        let mut doc = LayeredPsd::<u16>::new(w as u32, h as u32).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layers.psb");
        assert!(doc.write(&path, None, None, PsdVersion::Psb).is_err());
        doc.add_layer("only", &layer).unwrap();
        doc.write(&path, None, None, PsdVersion::Psb).unwrap();
        let parsed = parse(&std::fs::read(&path).unwrap());
        assert_eq!((parsed.version, parsed.depth), (2, 16));
        assert_eq!(parsed.layers[0].bounds, [2, 3, 7, 11]);
        let red: Vec<u8> = std::iter::repeat_n((40u16 * 257).to_be_bytes(), 8 * 5)
            .flatten()
            .collect();
        assert_eq!(parsed.layers[0].channel(0), red.as_slice());
    }

    #[test]
    fn version_follows_the_psd_limits() {
        assert_eq!(PsdVersion::for_image(30_000, 8_000, 1), PsdVersion::Psd);
        // 30000 x 15000 at 8 bits: 1.8 GB of pixels, stored twice.
        assert_eq!(PsdVersion::for_image(30_000, 15_000, 1), PsdVersion::Psb);
        assert_eq!(PsdVersion::for_image(30_001, 100, 1), PsdVersion::Psb);
        assert_eq!(PsdVersion::for_image(100, 30_001, 2), PsdVersion::Psb);
        // 16-bit 20000 x 10000: 1.6 GB of pixels, twice over, is past 2 GB.
        assert_eq!(PsdVersion::for_image(20_000, 10_000, 2), PsdVersion::Psb);
        assert_eq!(PsdVersion::for_image(20_000, 10_000, 1), PsdVersion::Psd);
    }

    #[test]
    fn rejects_sizes_outside_the_chosen_container() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.psd");
        let err = write_rgba8_psd_with_icc_and_xmp(
            &path,
            30_001,
            1,
            &vec![0u8; 30_001 * 4],
            None,
            None,
            PsdVersion::Psd,
        )
        .unwrap_err();
        assert!(err.to_string().contains("side limit"), "{err}");
        assert!(write_rgba8_psd_with_icc_and_xmp(
            &path,
            2,
            2,
            &[0u8; 15],
            None,
            None,
            PsdVersion::Psd
        )
        .is_err());
    }
}
