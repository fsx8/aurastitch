//! Legacy QuickTime/QTVR-ish MOV helpers.
//!
//! Scope: a strict, deterministic subset for interchange with legacy tooling.
//! We intentionally do not aim to be a full QuickTime/QuickTimeVR implementation.

use std::path::Path;

use anyhow::Context as _;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedJpegSample {
    pub width: u32,
    pub height: u32,
    pub jpeg_bytes: Vec<u8>,
}

/// Write a deterministic legacy `.mov` containing exactly one JPEG sample.
///
/// Notes:
/// - This is *not* a full QTVR implementation; it is a minimal QuickTime MOV.
/// - Uses 32-bit chunk offsets (`stco`), so the file must be <4GiB.
pub fn write_legacy_qtvr_mov_jpeg(
    path: &Path,
    width: u32,
    height: u32,
    jpeg: &[u8],
) -> anyhow::Result<()> {
    let bytes = write_legacy_qtvr_mov_jpeg_bytes(width, height, jpeg)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    std::fs::write(path, bytes).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

/// Same as [`write_legacy_qtvr_mov_jpeg`], but returns the movie bytes.
pub fn write_legacy_qtvr_mov_jpeg_bytes(
    width: u32,
    height: u32,
    jpeg: &[u8],
) -> anyhow::Result<Vec<u8>> {
    if width == 0 || height == 0 {
        anyhow::bail!("invalid dimensions {width}x{height}");
    }
    if jpeg.is_empty() {
        anyhow::bail!("jpeg sample is empty");
    }
    if width > u16::MAX as u32 || height > u16::MAX as u32 {
        anyhow::bail!(
            "legacy qtvr writer only supports dimensions up to {}x{}",
            u16::MAX,
            u16::MAX
        );
    }

    let mut w = AtomWriter::new();
    w.write_ftyp_qt();

    // `stco` will contain the absolute file offset of the JPEG bytes.
    let stco_chunk_offset_pos;

    w.start_atom(*b"moov");
    {
        w.write_mvhd(600, 600, 2);

        w.start_atom(*b"trak");
        {
            w.write_tkhd(1, 600, width, height);

            w.start_atom(*b"mdia");
            {
                w.write_mdhd(600, 600);
                w.write_hdlr_vide();

                w.start_atom(*b"minf");
                {
                    w.write_vmhd();
                    w.write_dinf_self_contained();

                    w.start_atom(*b"stbl");
                    {
                        w.write_stsd_jpeg(width, height);
                        w.write_stts_single_sample(600);
                        w.write_stsc_single();
                        w.write_stsz_single(jpeg.len() as u32);
                        stco_chunk_offset_pos = w.write_stco_single_placeholder();
                    }
                    w.end_atom(); // stbl
                }
                w.end_atom(); // minf
            }
            w.end_atom(); // mdia
        }
        w.end_atom(); // trak
    }
    w.end_atom(); // moov

    let jpeg_file_offset_u32;
    w.start_atom(*b"mdat");
    {
        let jpeg_file_offset = w.buf.len();
        if jpeg_file_offset > u32::MAX as usize {
            anyhow::bail!("legacy qtvr writer only supports files <4GiB (stco)");
        }
        jpeg_file_offset_u32 = jpeg_file_offset as u32;
        w.write_bytes(jpeg);
    }
    w.end_atom(); // mdat

    w.patch_be_u32(stco_chunk_offset_pos, jpeg_file_offset_u32)?;

    w.finish()
}

/// Extract the first JPEG sample from a legacy MOV.
pub fn extract_legacy_qtvr_first_jpeg(path: &Path) -> anyhow::Result<ExtractedJpegSample> {
    let bytes = crate::input_guard::read_regular_file(path)
        .with_context(|| format!("read {}", path.display()))?;
    extract_legacy_qtvr_first_jpeg_from_bytes(&bytes)
        .with_context(|| format!("parse {}", path.display()))
}

/// Same as [`extract_legacy_qtvr_first_jpeg`], but reads from an in-memory buffer.
pub fn extract_legacy_qtvr_first_jpeg_from_bytes(
    bytes: &[u8],
) -> anyhow::Result<ExtractedJpegSample> {
    let moov = find_child_atom(bytes, None, *b"moov").context("missing moov atom")?;
    let traks = find_children_atoms(bytes, Some(&moov), *b"trak");
    if traks.is_empty() {
        anyhow::bail!("missing trak atom");
    }

    let mut best_err: Option<anyhow::Error> = None;
    for trak in traks {
        match extract_jpeg_from_trak(bytes, &trak) {
            Ok(s) => return Ok(s),
            Err(e) => {
                best_err = Some(e);
            }
        }
    }

    Err(best_err.unwrap_or_else(|| anyhow::anyhow!("no supported JPEG track found")))
}

fn extract_jpeg_from_trak(bytes: &[u8], trak: &AtomRange) -> anyhow::Result<ExtractedJpegSample> {
    let mdia = find_child_atom(bytes, Some(trak), *b"mdia").context("trak missing mdia")?;
    let hdlr = find_child_atom(bytes, Some(&mdia), *b"hdlr").context("mdia missing hdlr")?;
    let handler = parse_hdlr_handler_type(bytes, &hdlr).context("parse hdlr")?;
    if handler != *b"vide" {
        anyhow::bail!("unsupported handler {:?}", fourcc_to_string(handler));
    }

    let stbl = find_path_atom(bytes, Some(trak), &[*b"mdia", *b"minf", *b"stbl"])
        .context("missing stbl")?;
    let stsd = find_child_atom(bytes, Some(&stbl), *b"stsd").context("missing stsd")?;
    let (codec, width, height) =
        parse_stsd_first_video_entry(bytes, &stsd).context("parse stsd")?;
    if codec != *b"jpeg" {
        anyhow::bail!("unsupported codec {:?}", fourcc_to_string(codec));
    }

    let stsc = find_child_atom(bytes, Some(&stbl), *b"stsc").context("missing stsc")?;
    ensure_stsc_single_sample_per_chunk(bytes, &stsc).context("unsupported stsc")?;

    let stsz = find_child_atom(bytes, Some(&stbl), *b"stsz").context("missing stsz")?;
    let sample_size = parse_stsz_single(bytes, &stsz).context("unsupported stsz")?;

    let stco = find_child_atom(bytes, Some(&stbl), *b"stco").context("missing stco")?;
    let chunk_offset = parse_stco_single(bytes, &stco).context("unsupported stco")?;

    let off = chunk_offset as usize;
    let end = off
        .checked_add(sample_size as usize)
        .ok_or_else(|| anyhow::anyhow!("sample size overflow"))?;
    if end > bytes.len() {
        anyhow::bail!("sample points outside file (offset={chunk_offset}, size={sample_size})");
    }

    Ok(ExtractedJpegSample {
        width,
        height,
        jpeg_bytes: bytes[off..end].to_vec(),
    })
}

#[derive(Debug, Clone, Copy)]
struct AtomRange {
    start: usize,
    end: usize,
    header_len: usize,
    typ: [u8; 4],
}

impl AtomRange {
    fn payload_start(&self) -> usize {
        self.start + self.header_len
    }

    fn payload_end(&self) -> usize {
        self.end
    }

    fn payload(&self) -> std::ops::Range<usize> {
        self.payload_start()..self.payload_end()
    }
}

fn read_be_u32(bytes: &[u8], off: usize) -> anyhow::Result<u32> {
    let b = bytes
        .get(off..off + 4)
        .ok_or_else(|| anyhow::anyhow!("unexpected EOF"))?;
    Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_be_u16(bytes: &[u8], off: usize) -> anyhow::Result<u16> {
    let b = bytes
        .get(off..off + 2)
        .ok_or_else(|| anyhow::anyhow!("unexpected EOF"))?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

fn fourcc_to_string(cc: [u8; 4]) -> String {
    cc.iter()
        .map(|&b| {
            if (0x20..=0x7E).contains(&b) {
                b as char
            } else {
                '.'
            }
        })
        .collect()
}

fn parse_atom_at(bytes: &[u8], start: usize) -> anyhow::Result<Option<AtomRange>> {
    if start + 8 > bytes.len() {
        return Ok(None);
    }
    let size32 = read_be_u32(bytes, start)? as u64;
    let typ_slice = bytes
        .get(start + 4..start + 8)
        .ok_or_else(|| anyhow::anyhow!("unexpected EOF"))?;
    let typ = [typ_slice[0], typ_slice[1], typ_slice[2], typ_slice[3]];

    let (size, header_len) = match size32 {
        0 => {
            // extends to end of file.
            ((bytes.len() - start) as u64, 8usize)
        }
        1 => {
            if start + 16 > bytes.len() {
                anyhow::bail!("invalid extended atom header");
            }
            let ext = {
                let b = bytes
                    .get(start + 8..start + 16)
                    .ok_or_else(|| anyhow::anyhow!("unexpected EOF"))?;
                u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
            };
            (ext, 16usize)
        }
        n => (n, 8usize),
    };

    if size < header_len as u64 {
        anyhow::bail!("invalid atom size for {}", fourcc_to_string(typ));
    }
    let end = start
        .checked_add(size as usize)
        .ok_or_else(|| anyhow::anyhow!("atom size overflow"))?;
    if end > bytes.len() {
        anyhow::bail!("atom {} extends past end of file", fourcc_to_string(typ));
    }
    Ok(Some(AtomRange {
        start,
        end,
        header_len,
        typ,
    }))
}

fn iter_child_atoms<'a>(
    bytes: &'a [u8],
    parent: Option<&'a AtomRange>,
) -> impl Iterator<Item = AtomRange> + 'a {
    let range = match parent {
        Some(p) => p.payload(),
        None => 0..bytes.len(),
    };
    let mut cursor = range.start;
    std::iter::from_fn(move || {
        if cursor >= range.end {
            return None;
        }
        let a = match parse_atom_at(bytes, cursor) {
            Ok(Some(a)) => a,
            Ok(None) => return None,
            Err(_) => return None,
        };
        if a.end <= cursor {
            return None;
        }
        cursor = a.end;
        Some(a)
    })
}

fn find_child_atom(bytes: &[u8], parent: Option<&AtomRange>, typ: [u8; 4]) -> Option<AtomRange> {
    iter_child_atoms(bytes, parent).find(|a| a.typ == typ)
}

fn find_children_atoms(bytes: &[u8], parent: Option<&AtomRange>, typ: [u8; 4]) -> Vec<AtomRange> {
    iter_child_atoms(bytes, parent)
        .filter(|a| a.typ == typ)
        .collect()
}

fn find_path_atom(
    bytes: &[u8],
    root: Option<&AtomRange>,
    path: &[[u8; 4]],
) -> anyhow::Result<AtomRange> {
    // The only panic path in this module used to be the trailing
    // `cur.unwrap()` here; it was logically unreachable (the loop bails on
    // any missing step) but the strict deterministic subset deserves
    // explicit errors instead of unwraps. An empty `path` with no `root`
    // now fails with a typed error rather than panicking.
    debug_assert!(
        !path.is_empty() || root.is_some(),
        "find_path_atom called with empty path and no root"
    );
    let mut cur = root.copied();
    for &step in path {
        let next = find_child_atom(bytes, cur.as_ref(), step);
        let Some(next) = next else {
            anyhow::bail!("missing atom {}", fourcc_to_string(step));
        };
        cur = Some(next);
    }
    cur.ok_or_else(|| anyhow::anyhow!("missing atom root"))
}

fn parse_hdlr_handler_type(bytes: &[u8], hdlr: &AtomRange) -> anyhow::Result<[u8; 4]> {
    // For our subset, accept both QuickTime and ISO/MP4-ish layouts.
    // We want the handler subtype/type which should be 4 bytes at a stable offset:
    // - QuickTime: version/flags(4) + component_type(4) + subtype(4)
    // - ISO:      version/flags(4) + pre_defined(4) + handler_type(4)
    let p = hdlr.payload_start();
    let off = p + 8;
    let b = bytes
        .get(off..off + 4)
        .ok_or_else(|| anyhow::anyhow!("hdlr too short"))?;
    Ok([b[0], b[1], b[2], b[3]])
}

fn parse_stsd_first_video_entry(
    bytes: &[u8],
    stsd: &AtomRange,
) -> anyhow::Result<([u8; 4], u32, u32)> {
    let p = stsd.payload_start();
    if stsd.payload_end() < p + 8 {
        anyhow::bail!("stsd too short");
    }
    // version/flags
    let _ = read_be_u32(bytes, p)?;
    let entry_count = read_be_u32(bytes, p + 4)?;
    if entry_count < 1 {
        anyhow::bail!("stsd has no entries");
    }
    let entry_start = p + 8;
    if stsd.payload_end() < entry_start + 8 {
        anyhow::bail!("stsd entry too short");
    }
    let entry_size = read_be_u32(bytes, entry_start)? as usize;
    if entry_size < 8 {
        anyhow::bail!("invalid stsd entry size");
    }
    let entry_end = entry_start + entry_size;
    if entry_end > stsd.payload_end() {
        anyhow::bail!("stsd entry extends past stsd");
    }
    let fmt_b = bytes
        .get(entry_start + 4..entry_start + 8)
        .ok_or_else(|| anyhow::anyhow!("stsd entry truncated"))?;
    let codec = [fmt_b[0], fmt_b[1], fmt_b[2], fmt_b[3]];

    // Parse width/height for VisualSampleEntry.
    if entry_size < 8 + 8 + 16 + 4 {
        anyhow::bail!("stsd visual entry too short");
    }
    let w = read_be_u16(bytes, entry_start + 32)? as u32;
    let h = read_be_u16(bytes, entry_start + 34)? as u32;
    Ok((codec, w, h))
}

fn ensure_stsc_single_sample_per_chunk(bytes: &[u8], stsc: &AtomRange) -> anyhow::Result<()> {
    let p = stsc.payload_start();
    if stsc.payload_end() < p + 8 {
        anyhow::bail!("stsc too short");
    }
    let _ = read_be_u32(bytes, p)?; // version/flags
    let entry_count = read_be_u32(bytes, p + 4)?;
    if entry_count != 1 {
        anyhow::bail!("unsupported stsc entry_count={entry_count}");
    }
    if stsc.payload_end() < p + 8 + 12 {
        anyhow::bail!("stsc entry truncated");
    }
    let _first_chunk = read_be_u32(bytes, p + 8)?;
    let samples_per_chunk = read_be_u32(bytes, p + 12)?;
    let _sd_index = read_be_u32(bytes, p + 16)?;
    if samples_per_chunk != 1 {
        anyhow::bail!("unsupported samples_per_chunk={samples_per_chunk}");
    }
    Ok(())
}

fn parse_stsz_single(bytes: &[u8], stsz: &AtomRange) -> anyhow::Result<u32> {
    let p = stsz.payload_start();
    if stsz.payload_end() < p + 12 {
        anyhow::bail!("stsz too short");
    }
    let _ = read_be_u32(bytes, p)?; // version/flags
    let sample_size = read_be_u32(bytes, p + 4)?;
    let sample_count = read_be_u32(bytes, p + 8)?;
    if sample_count != 1 {
        anyhow::bail!("unsupported sample_count={sample_count}");
    }
    if sample_size != 0 {
        return Ok(sample_size);
    }
    if stsz.payload_end() < p + 12 + 4 {
        anyhow::bail!("stsz table truncated");
    }
    read_be_u32(bytes, p + 12)
}

fn parse_stco_single(bytes: &[u8], stco: &AtomRange) -> anyhow::Result<u32> {
    let p = stco.payload_start();
    if stco.payload_end() < p + 12 {
        anyhow::bail!("stco too short");
    }
    let _ = read_be_u32(bytes, p)?; // version/flags
    let entry_count = read_be_u32(bytes, p + 4)?;
    if entry_count != 1 {
        anyhow::bail!("unsupported stco entry_count={entry_count}");
    }
    read_be_u32(bytes, p + 8)
}

struct AtomWriter {
    buf: Vec<u8>,
    stack: Vec<usize>,
    error: Option<anyhow::Error>,
}

impl AtomWriter {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            stack: Vec::new(),
            error: None,
        }
    }

    fn finish(self) -> anyhow::Result<Vec<u8>> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if !self.stack.is_empty() {
            anyhow::bail!("atom stack not empty at finish");
        }
        Ok(self.buf)
    }

    fn start_atom(&mut self, typ: [u8; 4]) {
        let start = self.buf.len();
        self.buf.extend_from_slice(&[0u8; 4]); // size placeholder
        self.buf.extend_from_slice(&typ);
        self.stack.push(start);
    }

    fn end_atom(&mut self) {
        let Some(start) = self.stack.pop() else {
            self.error = Some(anyhow::anyhow!("atom stack underflow"));
            return;
        };
        let size = self.buf.len() - start;
        // We intentionally do not implement 64-bit atom sizes in the writer subset.
        let Ok(size_u32) = u32::try_from(size) else {
            self.error = Some(anyhow::anyhow!("atom too large for legacy writer"));
            return;
        };
        self.buf[start..start + 4].copy_from_slice(&size_u32.to_be_bytes());
    }

    fn patch_be_u32(&mut self, pos: usize, v: u32) -> anyhow::Result<()> {
        let dst = self
            .buf
            .get_mut(pos..pos + 4)
            .ok_or_else(|| anyhow::anyhow!("patch out of range"))?;
        dst.copy_from_slice(&v.to_be_bytes());
        Ok(())
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    fn write_be_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    fn write_be_u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    fn write_be_i16(&mut self, v: i16) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    fn write_zeroes(&mut self, n: usize) {
        self.buf.extend(std::iter::repeat_n(0u8, n));
    }

    fn write_ftyp_qt(&mut self) {
        self.start_atom(*b"ftyp");
        self.write_bytes(b"qt  ");
        self.write_be_u32(0);
        self.write_bytes(b"qt  ");
        self.end_atom();
    }

    fn write_mvhd(&mut self, timescale: u32, duration: u32, next_track_id: u32) {
        self.start_atom(*b"mvhd");
        self.write_be_u32(0); // version/flags
        self.write_be_u32(0); // creation
        self.write_be_u32(0); // modification
        self.write_be_u32(timescale);
        self.write_be_u32(duration);
        self.write_be_u32(0x00010000); // rate 1.0
        self.write_be_u16(0); // volume 0 (no audio)
        self.write_zeroes(10); // reserved
        self.write_matrix_identity();
        self.write_be_u32(0); // preview_time
        self.write_be_u32(0); // preview_duration
        self.write_be_u32(0); // poster_time
        self.write_be_u32(0); // selection_time
        self.write_be_u32(0); // selection_duration
        self.write_be_u32(0); // current_time
        self.write_be_u32(next_track_id);
        self.end_atom();
    }

    fn write_tkhd(&mut self, track_id: u32, duration: u32, width: u32, height: u32) {
        self.start_atom(*b"tkhd");
        self.write_be_u32(0x00000007); // version=0, flags: enabled|in_movie|in_preview
        self.write_be_u32(0);
        self.write_be_u32(0);
        self.write_be_u32(track_id);
        self.write_be_u32(0); // reserved
        self.write_be_u32(duration);
        self.write_zeroes(8);
        self.write_be_u16(0); // layer
        self.write_be_u16(0); // alt group
        self.write_be_u16(0); // volume
        self.write_be_u16(0); // reserved
        self.write_matrix_identity();
        self.write_be_u32(width.saturating_mul(65536));
        self.write_be_u32(height.saturating_mul(65536));
        self.end_atom();
    }

    fn write_mdhd(&mut self, timescale: u32, duration: u32) {
        self.start_atom(*b"mdhd");
        self.write_be_u32(0); // version/flags
        self.write_be_u32(0);
        self.write_be_u32(0);
        self.write_be_u32(timescale);
        self.write_be_u32(duration);
        self.write_be_u16(0); // language
        self.write_be_u16(0); // quality
        self.end_atom();
    }

    fn write_hdlr_vide(&mut self) {
        self.start_atom(*b"hdlr");
        self.write_be_u32(0); // version/flags
        self.write_bytes(b"mhlr");
        self.write_bytes(b"vide");
        self.write_be_u32(0); // manufacturer
        self.write_be_u32(0); // flags
        self.write_be_u32(0); // flags mask
        self.write_bytes(&[0u8]); // name (null)
        self.end_atom();
    }

    fn write_vmhd(&mut self) {
        self.start_atom(*b"vmhd");
        self.write_be_u32(0x00000001); // version=0, flags=1
        self.write_be_u16(0); // graphics mode
        self.write_be_u16(0);
        self.write_be_u16(0);
        self.write_be_u16(0);
        self.end_atom();
    }

    fn write_dinf_self_contained(&mut self) {
        self.start_atom(*b"dinf");
        {
            self.start_atom(*b"dref");
            {
                self.write_be_u32(0); // version/flags
                self.write_be_u32(1); // entry_count
                self.start_atom(*b"url ");
                // flags=1 means self-contained.
                self.write_be_u32(0x00000001);
                self.end_atom();
            }
            self.end_atom();
        }
        self.end_atom();
    }

    fn write_stsd_jpeg(&mut self, width: u32, height: u32) {
        self.start_atom(*b"stsd");
        self.write_be_u32(0); // version/flags
        self.write_be_u32(1); // entry_count
        self.start_atom(*b"jpeg");
        {
            // SampleEntry (reserved + data_reference_index)
            self.write_zeroes(6);
            self.write_be_u16(1);

            // VisualSampleEntry
            self.write_be_u16(0); // pre_defined
            self.write_be_u16(0); // reserved
            self.write_be_u32(0);
            self.write_be_u32(0);
            self.write_be_u32(0);
            self.write_be_u16(width.min(u16::MAX as u32) as u16);
            self.write_be_u16(height.min(u16::MAX as u32) as u16);
            self.write_be_u32(0x00480000); // 72 dpi
            self.write_be_u32(0x00480000); // 72 dpi
            self.write_be_u32(0);
            self.write_be_u16(1); // frame_count
            self.write_compressor_name(b"JPEG");
            self.write_be_u16(24); // depth
            self.write_be_i16(-1); // pre_defined
        }
        self.end_atom();
        self.end_atom();
    }

    fn write_compressor_name(&mut self, name: &[u8]) {
        let mut buf = [0u8; 32];
        let n = name.len().min(31);
        buf[0] = n as u8;
        buf[1..1 + n].copy_from_slice(&name[..n]);
        self.write_bytes(&buf);
    }

    fn write_stts_single_sample(&mut self, sample_delta: u32) {
        self.start_atom(*b"stts");
        self.write_be_u32(0);
        self.write_be_u32(1);
        self.write_be_u32(1);
        self.write_be_u32(sample_delta);
        self.end_atom();
    }

    fn write_stsc_single(&mut self) {
        self.start_atom(*b"stsc");
        self.write_be_u32(0);
        self.write_be_u32(1);
        self.write_be_u32(1); // first chunk
        self.write_be_u32(1); // samples per chunk
        self.write_be_u32(1); // sample description index
        self.end_atom();
    }

    fn write_stsz_single(&mut self, sample_size: u32) {
        self.start_atom(*b"stsz");
        self.write_be_u32(0);
        self.write_be_u32(0); // uniform size 0 => table
        self.write_be_u32(1);
        self.write_be_u32(sample_size);
        self.end_atom();
    }

    fn write_stco_single_placeholder(&mut self) -> usize {
        self.start_atom(*b"stco");
        self.write_be_u32(0);
        self.write_be_u32(1);
        let pos = self.buf.len();
        self.write_be_u32(0);
        self.end_atom();
        pos
    }

    fn write_matrix_identity(&mut self) {
        // 3x3 matrix in 16.16 fixed point.
        self.write_be_u32(0x00010000);
        self.write_be_u32(0);
        self.write_be_u32(0);
        self.write_be_u32(0);
        self.write_be_u32(0x00010000);
        self.write_be_u32(0);
        self.write_be_u32(0);
        self.write_be_u32(0);
        self.write_be_u32(0x40000000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest as _;

    fn test_rgb(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0u8; (w as usize) * (h as usize) * 3];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) as usize) * 3;
                out[i] = ((x.wrapping_mul(31) ^ y.wrapping_mul(17)) & 255) as u8;
                out[i + 1] = ((x.wrapping_mul(7).wrapping_add(y.wrapping_mul(3))) & 255) as u8;
                out[i + 2] = (255u8).wrapping_sub(out[i]);
            }
        }
        out
    }

    fn encode_jpeg(w: u32, h: u32, rgb: &[u8], quality: u8) -> Vec<u8> {
        let mut cur = std::io::Cursor::new(Vec::new());
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut cur, quality);
        enc.encode(rgb, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        cur.into_inner()
    }

    #[test]
    fn write_and_extract_roundtrip_preserves_jpeg_bytes() {
        let w = 64;
        let h = 32;
        let rgb = test_rgb(w, h);
        let jpeg = encode_jpeg(w, h, &rgb, 90);

        let mov = write_legacy_qtvr_mov_jpeg_bytes(w, h, &jpeg).unwrap();
        let extracted = extract_legacy_qtvr_first_jpeg_from_bytes(&mov).unwrap();
        assert_eq!(extracted.width, w);
        assert_eq!(extracted.height, h);
        assert_eq!(extracted.jpeg_bytes, jpeg);
    }

    #[test]
    fn writer_is_deterministic_and_structure_is_stable() {
        let w = 64;
        let h = 32;
        let jpeg = encode_jpeg(w, h, &test_rgb(w, h), 90);
        let a = write_legacy_qtvr_mov_jpeg_bytes(w, h, &jpeg).unwrap();
        let b = write_legacy_qtvr_mov_jpeg_bytes(w, h, &jpeg).unwrap();
        assert_eq!(a, b);

        // Structure smoke: top-level atoms in a stable order.
        let top: Vec<[u8; 4]> = iter_child_atoms(&a, None).map(|x| x.typ).collect();
        assert_eq!(top, vec![*b"ftyp", *b"moov", *b"mdat"]);

        // Regression guard: stable checksum for the whole file (including atom sizing/offset patching).
        let got = sha2::Sha256::digest(&a);
        let got_hex = hex::encode(got);
        // If this changes intentionally, update and document why.
        assert_eq!(
            got_hex,
            "00a814b0cb604c14072c33fef9872f7942c16fa09c7286cbef8cc609d2c38efb"
        );
    }

    #[test]
    fn extraction_errors_are_actionable() {
        let bad = b"not a mov";
        let err = extract_legacy_qtvr_first_jpeg_from_bytes(bad).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("moov") || msg.contains("atom") || msg.contains("trak"),
            "msg={msg}"
        );
    }

    #[test]
    fn writer_rejects_dimensions_larger_than_visual_sample_entry_limit() {
        let jpeg = encode_jpeg(1, 1, &test_rgb(1, 1), 90);
        let err = write_legacy_qtvr_mov_jpeg_bytes(70000, 1, &jpeg).unwrap_err();
        assert!(err.to_string().contains("supports dimensions up to"));
    }

    #[test]
    fn extraction_rejects_unsupported_video_codec() {
        let w = 16;
        let h = 8;
        let jpeg = encode_jpeg(w, h, &test_rgb(w, h), 90);
        let mut mov = write_legacy_qtvr_mov_jpeg_bytes(w, h, &jpeg).unwrap();
        let pos = mov
            .windows(4)
            .position(|chunk| chunk == b"jpeg")
            .expect("test MOV should contain jpeg codec fourcc");
        mov[pos..pos + 4].copy_from_slice(b"png ");

        let err = extract_legacy_qtvr_first_jpeg_from_bytes(&mov).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("unsupported codec"), "{msg}");
    }
}
