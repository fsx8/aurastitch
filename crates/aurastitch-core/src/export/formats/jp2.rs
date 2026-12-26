//! JPEG 2000 (JP2 container) encode support.
//!
//! The `jpeg2k` crate (0.10.x) supplies the decoder path (`crate::input`) but
//! keeps its own encoder constructors `pub(crate)`, so encoding is implemented
//! directly on the `openjpeg-sys` bindings that `jpeg2k` already builds
//! (same OpenJPEG version, statically linked — no system dependency beyond
//! what the decode path already pulls in).
//!
//! Determinism: the encoder parameters are fixed (see
//! [`JPEG2000_ENCODE_POLICY`]) and the codec is pinned to zero worker threads,
//! so identical pixels produce an identical file for a given OpenJPEG version.
//!
//! XMP metadata rides in a `uuid` box spliced between the `jp2h` header box
//! and the `jp2c` codestream box ([`jp2_insert_xmp_uuid_box`]); without XMP
//! the output is byte-identical to the bare encoder stream.

use std::os::raw::{c_int, c_void};

use openjpeg_sys::{
    opj_codec_t, opj_cparameters_t, opj_image_t, opj_stream_t, CODEC_FORMAT, COLOR_SPACE,
    OPJ_FALSE, OPJ_TRUE,
};

/// Deterministic JPEG 2000 encode settings used for fixtures and production
/// output (the encode-side counterpart of `crate::input::JPEG2000_DECODE_POLICY`).
///
/// AuraStitch writes a JP2 container (`OPJ_CODEC_JP2`) with the reversible
/// 5/3 (lossless) DWT, a single full-image tile, a single quality layer
/// (rate 0 = lossless), LRCP progression, 64x64 code-blocks, no multiple
/// component transform, no precinct narrowing, and no worker threads
/// (`opj_codec_set_threads(codec, 0)`, which also overrides any
/// `OPJ_NUM_THREADS` environment influence). Resolution levels are reduced
/// from the OpenJPEG default of 6 when the image is smaller than
/// `2^(numresolutions-1)`, as the OpenJPEG tooling does.
pub const JPEG2000_ENCODE_POLICY: &str =
    "JP2 container, reversible 5/3 (lossless) DWT, single tile, single quality layer \
     (rate 0), LRCP, 64x64 code-blocks, no MCT, single-threaded";

/// Output-stream state handed to the OpenJPEG stream callbacks through
/// `opj_stream_set_user_data`.
#[derive(Default)]
struct MemoryStream {
    buf: Vec<u8>,
    pos: usize,
}

impl MemoryStream {
    /// Extends the buffer with zeros; false when the memory is not there. The
    /// callbacks may not panic, so a failed allocation is an error to OpenJPEG.
    fn grow_to(&mut self, len: usize) -> bool {
        let more = len.saturating_sub(self.buf.len());
        if self.buf.try_reserve(more).is_err() {
            return false;
        }
        self.buf.resize(self.buf.len() + more, 0);
        true
    }

    fn move_to(&mut self, pos: usize) -> bool {
        let there = pos <= self.buf.len() || self.grow_to(pos);
        if there {
            self.pos = pos;
        }
        there
    }
}

/// `opj_stream_write_fn`: append `p_nb_bytes` from `p_buffer` at the current
/// position; returns bytes written (0 signals a stream error to OpenJPEG).
unsafe extern "C" fn stream_write(
    p_buffer: *mut c_void,
    p_nb_bytes: usize,
    p_user_data: *mut c_void,
) -> usize {
    // A slice may not be longer than `isize::MAX` bytes.
    if p_user_data.is_null()
        || p_buffer.is_null()
        || p_nb_bytes == 0
        || isize::try_from(p_nb_bytes).is_err()
    {
        return 0;
    }
    let state = &mut *(p_user_data as *mut MemoryStream);
    let bytes = std::slice::from_raw_parts(p_buffer.cast::<u8>(), p_nb_bytes);
    let Some(end) = state.pos.checked_add(bytes.len()) else {
        return 0;
    };
    if end > state.buf.len() && !state.grow_to(end) {
        return 0;
    }
    state.buf[state.pos..end].copy_from_slice(bytes);
    state.pos = end;
    bytes.len()
}

/// `opj_stream_seek_fn`: absolute seek (SEEK_SET). The JP2 writer seeks back
/// to patch box lengths, so the position is rewound and later writes
/// overwrite in place.
unsafe extern "C" fn stream_seek(p_nb_bytes: i64, p_user_data: *mut c_void) -> c_int {
    if p_user_data.is_null() {
        return OPJ_FALSE as c_int;
    }
    let state = &mut *(p_user_data as *mut MemoryStream);
    let moved = usize::try_from(p_nb_bytes).is_ok_and(|target| state.move_to(target));
    (if moved { OPJ_TRUE } else { OPJ_FALSE }) as c_int
}

/// `opj_stream_skip_fn`: relative forward/backward skip from the current
/// position; returns the number of bytes skipped (negative on failure).
unsafe extern "C" fn stream_skip(p_nb_bytes: i64, p_user_data: *mut c_void) -> i64 {
    if p_user_data.is_null() {
        return -1;
    }
    let state = &mut *(p_user_data as *mut MemoryStream);
    let target = i64::try_from(state.pos)
        .ok()
        .and_then(|pos| pos.checked_add(p_nb_bytes))
        .and_then(|target| usize::try_from(target).ok());
    if target.is_some_and(|target| state.move_to(target)) {
        p_nb_bytes
    } else {
        -1
    }
}

/// Collected OpenJPEG error-handler messages (included in encode failures so
/// the actionable-policy message keeps the library's own diagnostic).
#[derive(Default)]
struct ErrorLog(String);

/// OpenJPEG error callback (`opj_msg_callback` signature).
unsafe extern "C" fn jp2_error_callback(msg: *const std::os::raw::c_char, user_data: *mut c_void) {
    if user_data.is_null() || msg.is_null() {
        return;
    }
    let log = &mut *(user_data as *mut ErrorLog);
    let cstr = std::ffi::CStr::from_ptr(msg);
    let text = cstr.to_string_lossy();
    if !text.ends_with('\n') {
        log.0.push(' ');
    }
    log.0.push_str(&text);
}

/// RAII guard so the codec/stream/image pointers are destroyed even when an
/// encode step fails.
struct EncodeResources {
    codec: *mut opj_codec_t,
    stream: *mut opj_stream_t,
    image: *mut opj_image_t,
    stream_state: *mut MemoryStream,
    /// Registered with the codec, which can report errors until it is
    /// destroyed, so it is freed last.
    error_log: *mut ErrorLog,
}

impl Drop for EncodeResources {
    fn drop(&mut self) {
        unsafe {
            if !self.stream.is_null() {
                openjpeg_sys::opj_stream_destroy(self.stream);
            }
            if !self.stream_state.is_null() {
                drop(Box::from_raw(self.stream_state));
            }
            if !self.image.is_null() {
                openjpeg_sys::opj_image_destroy(self.image);
            }
            if !self.codec.is_null() {
                openjpeg_sys::opj_destroy_codec(self.codec);
            }
            drop(Box::from_raw(self.error_log));
        }
    }
}

fn clamp_numresolutions(w: u32, h: u32) -> c_int {
    let mut numres: c_int = 6;
    let (w, h) = (w.max(1) as i64, h.max(1) as i64);
    while numres > 1 && (w < (1i64 << (numres - 1)) || h < (1i64 << (numres - 1))) {
        numres -= 1;
    }
    numres
}

/// Encode interleaved samples as a lossless JP2. `samples` is interleaved
/// `comps`-channel data (`prec` bits per sample, unsigned), e.g. RGB8
/// (`comps = 3`, `prec = 8`) or RGB16 (`comps = 3`, `prec = 16`).
fn encode_jp2_bytes(
    w: u32,
    h: u32,
    samples_u8: &[u8],
    samples_u16: &[u16],
    comps: usize,
    prec: u32,
) -> anyhow::Result<Vec<u8>> {
    if w == 0 || h == 0 {
        anyhow::bail!("invalid JP2 dimensions {w}x{h}");
    }
    let expected = (w as usize)
        .saturating_mul(h as usize)
        .saturating_mul(comps);
    let len_ok = if prec <= 8 {
        samples_u8.len() == expected
    } else {
        samples_u16.len() == expected
    };
    anyhow::ensure!(
        len_ok,
        "sample buffer length mismatch for {w}x{h}x{comps} (expected {expected} samples)"
    );
    anyhow::ensure!(
        prec == 8 || prec == 16,
        "unsupported JP2 precision {prec} (expected 8 or 16)"
    );

    // Interleaved input -> per-component i32 planes, as OpenJPEG expects.
    let n = (w as usize) * (h as usize);
    let mut planes: Vec<Vec<i32>> = vec![Vec::with_capacity(n); comps];
    for p in 0..n {
        for (c, plane) in planes.iter_mut().enumerate() {
            let v = if prec <= 8 {
                samples_u8[p * comps + c] as i32
            } else {
                samples_u16[p * comps + c] as i32
            };
            plane.push(v);
        }
    }

    let mut cmptparms: Vec<openjpeg_sys::opj_image_comptparm> = (0..comps)
        .map(|_| openjpeg_sys::opj_image_comptparm {
            dx: 1,
            dy: 1,
            w,
            h,
            x0: 0,
            y0: 0,
            prec,
            bpp: prec,
            sgnd: 0,
        })
        .collect();

    unsafe {
        let image = openjpeg_sys::opj_image_create(
            comps as u32,
            cmptparms.as_mut_ptr(),
            COLOR_SPACE::OPJ_CLRSPC_SRGB,
        );
        let mut res = EncodeResources {
            codec: std::ptr::null_mut(),
            stream: std::ptr::null_mut(),
            image,
            stream_state: std::ptr::null_mut(),
            error_log: Box::into_raw(Box::default()),
        };
        anyhow::ensure!(
            !res.image.is_null(),
            "JPEG 2000 encode failed ({JPEG2000_ENCODE_POLICY}): opj_image_create returned null"
        );
        // opj_image_create fills the components but leaves the image extent
        // zeroed (calloc); the reference grid extent must be set explicitly
        // or opj_start_compress rejects the image.
        (*res.image).x0 = 0;
        (*res.image).y0 = 0;
        (*res.image).x1 = w;
        (*res.image).y1 = h;
        // Fill the per-component planes.
        for (c, plane) in planes.iter().enumerate() {
            let comp = &mut *(*res.image).comps.add(c);
            std::ptr::copy_nonoverlapping(plane.as_ptr(), comp.data, n);
        }

        let codec = openjpeg_sys::opj_create_compress(CODEC_FORMAT::OPJ_CODEC_JP2);
        anyhow::ensure!(
            !codec.is_null(),
            "JPEG 2000 encode failed ({JPEG2000_ENCODE_POLICY}): opj_create_compress returned null"
        );
        res.codec = codec;

        // Collect library error messages for the failure path.
        openjpeg_sys::opj_set_error_handler(
            codec,
            Some(jp2_error_callback),
            res.error_log.cast::<c_void>(),
        );

        // Single worker thread: deterministic output regardless of
        // OPJ_NUM_THREADS and host CPU count.
        openjpeg_sys::opj_codec_set_threads(codec, 0);

        let mut params: opj_cparameters_t = std::mem::zeroed();
        openjpeg_sys::opj_set_default_encoder_parameters(&mut params);
        params.tcp_numlayers = 1;
        params.cp_disto_alloc = 1; // rate-allocation mode; rate 0 == lossless
        params.tcp_rates[0] = 0.0;
        params.numresolution = clamp_numresolutions(w, h);
        params.tcp_mct = 0; // no multiple component transform
        params.prog_order = openjpeg_sys::PROG_ORDER::OPJ_LRCP;

        if openjpeg_sys::opj_setup_encoder(codec, &mut params, res.image) == 0 {
            let msg = (*res.error_log).0.clone();
            anyhow::bail!(
                "JPEG 2000 encode failed ({JPEG2000_ENCODE_POLICY}): opj_setup_encoder{}",
                if msg.is_empty() {
                    String::new()
                } else {
                    format!(": {msg}")
                }
            );
        }

        let state = Box::into_raw(Box::<MemoryStream>::default());
        let stream = openjpeg_sys::opj_stream_default_create(OPJ_FALSE as c_int);
        if stream.is_null() {
            // state is freed by the EncodeResources drop on the error path.
            drop(Box::from_raw(state));
            anyhow::bail!(
                "JPEG 2000 encode failed ({JPEG2000_ENCODE_POLICY}): opj_stream_default_create returned null"
            );
        }
        res.stream = stream;
        res.stream_state = state;
        // The free-user-data callback is left null: the state box is dropped
        // by EncodeResources, not by opj_stream_destroy.
        openjpeg_sys::opj_stream_set_user_data(stream, state.cast::<c_void>(), None);
        openjpeg_sys::opj_stream_set_write_function(stream, Some(stream_write));
        openjpeg_sys::opj_stream_set_seek_function(stream, Some(stream_seek));
        openjpeg_sys::opj_stream_set_skip_function(stream, Some(stream_skip));

        let fail = |step: &str, log: &str| -> anyhow::Error {
            anyhow::anyhow!(
                "JPEG 2000 encode failed ({JPEG2000_ENCODE_POLICY}): {step}{}",
                if log.is_empty() {
                    String::new()
                } else {
                    format!(": {log}")
                }
            )
        };

        let mut step = "opj_start_compress";
        let mut ok = openjpeg_sys::opj_start_compress(codec, res.image, stream) != 0;
        if ok {
            step = "opj_encode";
            ok = openjpeg_sys::opj_encode(codec, stream) != 0;
        }
        if ok {
            step = "opj_end_compress";
            ok = openjpeg_sys::opj_end_compress(codec, stream) != 0;
        }
        if !ok {
            let log = (*res.error_log).0.clone();
            return Err(fail(step, &log));
        }

        let buf = std::mem::take(&mut (*res.stream_state).buf);
        Ok(buf)
    }
}

fn write_bytes(path: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

/// Signature box every JP2 container starts with (12 bytes: length + `jP  ` +
/// the 0D0A870A marker; shared with the read path's sniff constant).
const JP2_SIGNATURE: &[u8] = b"\x00\x00\x00\x0cjP  \r\n\x87\n";

/// XMP UUID box identifier (Adobe XMP Part 3). Shared with the read path —
/// `crate::input` extracts XMP from `uuid` boxes carrying exactly this UUID,
/// so the splice below round-trips through the production extractor.
const JPEG2000_XMP_UUID: [u8; 16] = crate::input::JPEG2000_XMP_UUID;

/// True when a `uuid` box payload carries the standard XMP UUID.
fn is_xmp_uuid_payload(payload: &[u8]) -> bool {
    payload.len() > JPEG2000_XMP_UUID.len() && payload[..16] == JPEG2000_XMP_UUID
}

/// Insert (or replace) an XMP packet into JP2 encoder output as a `uuid`
/// metadata box (Adobe XMP Part 3), placed between the `jp2h` header box and
/// the `jp2c` codestream box.
///
/// The vendored OpenJPEG encoder exposes no metadata-box API, so the box is
/// spliced into our own encoder output: a JP2 file is a flat sequence of
/// (u32 big-endian length, 4-byte type) boxes and our encoder always emits
/// the `jP` signature, `ftyp`, `jp2h`, `jp2c` sequence in that order. An
/// existing XMP `uuid` box is dropped first, so splicing is idempotent and
/// deterministic (exactly one XMP box, always at the same offset for a given
/// codestream).
///
/// Box layout: 4-byte length, `uuid` type, the 16-byte XMP UUID, then the
/// packet 0-padded so the box payload (UUID + data) is a multiple of 16
/// bytes (XDR-style alignment per ISO 15444-1 §I.5.3.1). The production
/// reader ([`crate::input::extract_jpeg2000_xmp_packet`]) strips the trailing
/// padding, so the splice round-trips byte-for-byte.
pub fn jp2_insert_xmp_uuid_box(jp2_bytes: &[u8], xmp_packet: &str) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(
        !xmp_packet.is_empty(),
        "cannot embed an empty XMP packet in JP2"
    );
    anyhow::ensure!(
        jp2_bytes.len() >= JP2_SIGNATURE.len()
            && &jp2_bytes[..JP2_SIGNATURE.len()] == JP2_SIGNATURE,
        "not a JP2 container (missing signature box)"
    );

    // Box walk: find the insertion point (immediately before the first `jp2c`
    // box, which our encoder places after `jp2h`) and any existing XMP `uuid`
    // boxes to replace.
    let mut offset = JP2_SIGNATURE.len();
    let mut saw_header = false;
    let mut insert_at = None;
    let mut drop_ranges: Vec<(usize, usize)> = Vec::new();
    while offset + 8 <= jp2_bytes.len() {
        let box_len =
            u32::from_be_bytes(jp2_bytes[offset..offset + 4].try_into().unwrap()) as usize;
        let box_type = &jp2_bytes[offset + 4..offset + 8];
        let (header_len, total_len) = if box_len == 1 {
            anyhow::ensure!(
                offset + 16 <= jp2_bytes.len(),
                "truncated JP2 (XL box length)"
            );
            let large = u64::from_be_bytes(jp2_bytes[offset + 8..offset + 16].try_into().unwrap());
            (16usize, large as usize)
        } else if box_len == 0 {
            // Length-to-end-of-file box; our encoder never emits one.
            (8usize, jp2_bytes.len() - offset)
        } else {
            (8usize, box_len)
        };
        let payload = crate::input_guard::slice_at(jp2_bytes, offset, total_len)
            .and_then(|whole| whole.get(header_len..))
            .ok_or_else(|| anyhow::anyhow!("truncated JP2 box walk at offset {offset}"))?;
        let box_end = offset + total_len;
        if box_type == b"jp2h" {
            saw_header = true;
        } else if box_type == b"jp2c" {
            anyhow::ensure!(
                saw_header,
                "JP2 missing jp2h header box before jp2c; cannot place XMP"
            );
            insert_at = Some(offset);
            break;
        } else if box_type == b"uuid" && is_xmp_uuid_payload(payload) {
            drop_ranges.push((offset, box_end));
        }
        offset = box_end;
    }
    let insert_at = insert_at
        .ok_or_else(|| anyhow::anyhow!("JP2 missing jp2c codestream box; cannot place XMP"))?;

    // Build the box: UUID + packet, 0-padded to a 16-byte payload alignment.
    let xmp = xmp_packet.as_bytes();
    let padded_len = xmp.len().div_ceil(16) * 16;
    let payload_len = JPEG2000_XMP_UUID.len() + padded_len;
    let total_len = 8 + payload_len;
    anyhow::ensure!(
        total_len <= u32::MAX as usize,
        "JP2 XMP uuid box exceeds the 32-bit box length limit"
    );
    let mut box_bytes = Vec::with_capacity(total_len);
    box_bytes.extend_from_slice(&(total_len as u32).to_be_bytes());
    box_bytes.extend_from_slice(b"uuid");
    box_bytes.extend_from_slice(&JPEG2000_XMP_UUID);
    box_bytes.extend_from_slice(xmp);
    box_bytes.resize(total_len, 0);

    // Splice: skip replaced XMP boxes (all precede jp2c for our output), then
    // insert before jp2c.
    let mut out = Vec::with_capacity(jp2_bytes.len() + box_bytes.len());
    let mut src = 0usize;
    for (start, end) in &drop_ranges {
        out.extend_from_slice(&jp2_bytes[src..*start]);
        src = *end;
    }
    out.extend_from_slice(&jp2_bytes[src..insert_at]);
    out.extend_from_slice(&box_bytes);
    out.extend_from_slice(&jp2_bytes[insert_at..]);
    Ok(out)
}

/// `write_rgb8_jp2` plus an optional XMP packet (JP2 `uuid` box; see
/// [`jp2_insert_xmp_uuid_box`]). `None` keeps the output byte-identical to
/// [`write_rgb8_jp2`].
pub fn write_rgb8_jp2_with_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb: &[u8],
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    let mut bytes = encode_jp2_bytes(w, h, rgb, &[], 3, 8)?;
    if let Some(packet) = xmp_packet {
        bytes = jp2_insert_xmp_uuid_box(&bytes, packet)?;
    }
    write_bytes(path, &bytes)
}

/// `write_rgb16_jp2` plus an optional XMP packet (JP2 `uuid` box; see
/// [`jp2_insert_xmp_uuid_box`]). `None` keeps the output byte-identical to
/// [`write_rgb16_jp2`].
pub fn write_rgb16_jp2_with_xmp(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    let mut bytes = encode_jp2_bytes(w, h, &[], rgb16, 3, 16)?;
    if let Some(packet) = xmp_packet {
        bytes = jp2_insert_xmp_uuid_box(&bytes, packet)?;
    }
    write_bytes(path, &bytes)
}

/// Write an 8-bit RGB JPEG 2000 file (`lossless` per
/// [`JPEG2000_ENCODE_POLICY`]). `rgb` is interleaved RGB, 3 samples per pixel.
pub fn write_rgb8_jp2(path: &std::path::Path, w: u32, h: u32, rgb: &[u8]) -> anyhow::Result<()> {
    write_rgb8_jp2_with_xmp(path, w, h, rgb, None)
}

/// Write a 16-bit RGB JPEG 2000 file (`lossless` per
/// [`JPEG2000_ENCODE_POLICY`]). `rgb16` is interleaved RGB, 3 samples per pixel.
pub fn write_rgb16_jp2(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgb16: &[u16],
) -> anyhow::Result<()> {
    write_rgb16_jp2_with_xmp(path, w, h, rgb16, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> tempfile::TempDir {
        let target_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let dir = tempfile::tempdir_in(&target_dir).unwrap();
        std::fs::create_dir_all(dir.path().join(name)).unwrap();
        dir
    }

    #[test]
    fn stream_callbacks_refuse_bad_arguments() {
        let mut state = MemoryStream::default();
        let user = (&raw mut state).cast::<c_void>();
        let mut data = [1u8, 2, 3];
        let from = data.as_mut_ptr().cast::<c_void>();
        unsafe {
            assert_eq!(stream_write(from, 3, user), 3);
            assert_eq!(stream_write(std::ptr::null_mut(), 3, user), 0);
            assert_eq!(stream_write(from, usize::MAX, user), 0);
            assert_eq!(stream_skip(i64::MAX, user), -1);
            assert_eq!(stream_skip(i64::MIN, user), -1);
            assert_eq!(stream_skip(-2, user), -2);
            assert_eq!(stream_seek(-1, user), OPJ_FALSE as c_int);
            assert_eq!(stream_seek(i64::MAX, user), OPJ_FALSE as c_int);
            assert_eq!(stream_write(from, 1, user), 1);
            assert_eq!(stream_seek(5, user), OPJ_TRUE as c_int);
        }
        assert_eq!((state.buf.as_slice(), state.pos), (&[1, 1, 3, 0, 0][..], 5));
    }

    #[test]
    fn the_error_log_belongs_to_the_encoder_resources() {
        let mut resources = EncodeResources {
            codec: std::ptr::null_mut(),
            stream: std::ptr::null_mut(),
            image: std::ptr::null_mut(),
            stream_state: std::ptr::null_mut(),
            error_log: Box::into_raw(Box::default()),
        };
        unsafe {
            resources.codec = openjpeg_sys::opj_create_compress(CODEC_FORMAT::OPJ_CODEC_JP2);
            let user = resources.error_log.cast::<c_void>();
            openjpeg_sys::opj_set_error_handler(resources.codec, Some(jp2_error_callback), user);
            jp2_error_callback(c"late message".as_ptr(), user);
            assert_eq!((*resources.error_log).0, " late message");
        }
        drop(resources);
    }

    /// Round-trip through the production JP2 decode path (`load_image`,
    /// the `jpeg2k` decoder): lossless means exact pixel equality.
    #[test]
    fn jp2_rgb8_roundtrips_through_decoder() {
        let dir = test_dir("jp2_rgb8");
        let path = dir.path().join("rgb8.jp2");
        let w = 7u32;
        let h = 5u32;
        let rgb: Vec<u8> = (0..(w * h * 3) as usize)
            .map(|i| (i * 37 % 256) as u8)
            .collect();
        write_rgb8_jp2(&path, w, h, &rgb).unwrap();

        let img = crate::input::load_image(&path).unwrap().to_rgb8();
        assert_eq!((img.width(), img.height()), (w, h));
        assert_eq!(img.into_raw(), rgb);
    }

    #[test]
    fn jp2_rgb16_roundtrips_through_decoder() {
        let dir = test_dir("jp2_rgb16");
        let path = dir.path().join("rgb16.jp2");
        let w = 5u32;
        let h = 3u32;
        let rgb16: Vec<u16> = (0..(w * h * 3) as usize)
            .map(|i| (i * 997 % 65536) as u16)
            .collect();
        write_rgb16_jp2(&path, w, h, &rgb16).unwrap();

        let img = crate::input::load_image(&path).unwrap();
        // The production decoder maps 16-bit JP2 to Rgb16/Rgba16; both must
        // reproduce the exact samples for a lossless encode.
        let decoded = match img {
            image::DynamicImage::ImageRgb16(img) => img.into_raw(),
            image::DynamicImage::ImageRgba16(img) => {
                let rgba = img.into_raw();
                rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect()
            }
            other => panic!("unexpected decode type for 16-bit jp2: {other:?}"),
        };
        assert_eq!(decoded, rgb16);
    }

    /// Tiny images must encode (resolution levels are clamped down from the
    /// OpenJPEG default of 6) and stay lossless.
    #[test]
    fn jp2_tiny_image_roundtrips() {
        let dir = test_dir("jp2_tiny");
        let path = dir.path().join("tiny.jp2");
        let rgb = vec![255u8, 0, 0, 0, 255, 0, 0, 0, 255, 9, 99, 199];
        write_rgb8_jp2(&path, 2, 2, &rgb).unwrap();
        let img = crate::input::load_image(&path).unwrap().to_rgb8();
        assert_eq!(img.into_raw(), rgb);
    }

    #[test]
    fn jp2_rejects_bad_buffer_length() {
        let dir = test_dir("jp2_badlen");
        let path = dir.path().join("bad.jp2");
        let err = write_rgb8_jp2(&path, 2, 2, &[1, 2, 3, 4]).unwrap_err();
        assert!(err.to_string().contains("sample buffer length mismatch"));
    }

    /// Determinism: identical pixels encode to an identical file (same
    /// library build, pinned settings, no worker threads).
    #[test]
    fn jp2_encoding_is_deterministic() {
        let dir = test_dir("jp2_determinism");
        let w = 9u32;
        let h = 4u32;
        let rgb: Vec<u8> = (0..(w * h * 3) as usize)
            .map(|i| (i * 13 % 251) as u8)
            .collect();

        let a = dir.path().join("a.jp2");
        let b = dir.path().join("b.jp2");
        write_rgb8_jp2(&a, w, h, &rgb).unwrap();
        write_rgb8_jp2(&b, w, h, &rgb).unwrap();
        assert_eq!(
            std::fs::read(&a).unwrap(),
            std::fs::read(&b).unwrap(),
            "same pixels must produce byte-identical JP2 output"
        );
    }

    fn sample_xmp() -> String {
        crate::export::metadata::build_xmp_packet(
            &crate::export::metadata::OutputMetadata {
                heading_deg: Some(12.5),
                ..Default::default()
            },
            2,
            2,
            false,
        )
    }

    /// Write with XMP, decode through the production loader: pixels must
    /// survive losslessly and the production XMP extractor
    /// (`crate::input::extract_jpeg2000_xmp_packet`) must return the exact
    /// packet (the splice's read-back oracle).
    #[test]
    fn jp2_rgb8_with_xmp_roundtrips_through_production_reader() {
        let dir = test_dir("jp2_xmp_rgb8");
        let path = dir.path().join("xmp.jp2");
        let w = 4u32;
        let h = 3u32;
        let rgb: Vec<u8> = (0..(w * h * 3) as usize)
            .map(|i| (i * 53 % 256) as u8)
            .collect();
        let xmp = sample_xmp();
        write_rgb8_jp2_with_xmp(&path, w, h, &rgb, Some(&xmp)).unwrap();

        let img = crate::input::load_image(&path).unwrap().to_rgb8();
        assert_eq!(img.into_raw(), rgb, "XMP splice must keep pixels lossless");

        let bytes = std::fs::read(&path).unwrap();
        let extracted = crate::input::extract_jpeg2000_xmp_packet(&bytes).unwrap();
        assert_eq!(extracted, xmp, "production reader must recover the packet");
    }

    /// 16-bit variant: the splice must preserve exact 16-bit samples and the
    /// packet must round-trip through the production extractor.
    #[test]
    fn jp2_rgb16_with_xmp_roundtrips_through_production_reader() {
        let dir = test_dir("jp2_xmp_rgb16");
        let path = dir.path().join("xmp16.jp2");
        let w = 3u32;
        let h = 2u32;
        let rgb16: Vec<u16> = (0..(w * h * 3) as usize)
            .map(|i| (i * 991 % 65536) as u16)
            .collect();
        let xmp = sample_xmp();
        write_rgb16_jp2_with_xmp(&path, w, h, &rgb16, Some(&xmp)).unwrap();

        let img = crate::input::load_image(&path).unwrap();
        let decoded = match img {
            image::DynamicImage::ImageRgb16(img) => img.into_raw(),
            image::DynamicImage::ImageRgba16(img) => {
                let rgba = img.into_raw();
                rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect()
            }
            other => panic!("unexpected decode type for 16-bit jp2: {other:?}"),
        };
        assert_eq!(decoded, rgb16);

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            crate::input::extract_jpeg2000_xmp_packet(&bytes).unwrap(),
            xmp
        );
    }

    /// Box-walk layout: the XMP `uuid` box sits between `jp2h` and `jp2c`,
    /// carries the standard XMP UUID, and the packet is 0-padded to a 16-byte
    /// payload alignment (odd-length input exercises the padding path).
    #[test]
    fn jp2_xmp_box_walk_layout_and_odd_length_padding() {
        let dir = test_dir("jp2_xmp_layout");
        let path = dir.path().join("layout.jp2");
        let rgb = vec![1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        write_rgb8_jp2(&path, 2, 2, &rgb).unwrap();
        let plain = std::fs::read(&path).unwrap();

        let odd_packet = "abc"; // 3 bytes -> padded to 16 with NULs
        let spliced = jp2_insert_xmp_uuid_box(&plain, odd_packet).unwrap();
        assert_ne!(spliced, plain, "splice must change the bytes");

        // Walk the spliced container: exactly one new uuid box, sitting
        // between jp2h and jp2c.
        let mut offset = JP2_SIGNATURE.len();
        let mut order: Vec<(Vec<u8>, usize, usize)> = Vec::new(); // (type, payload start, payload end)
        while offset + 8 <= spliced.len() {
            let len = u32::from_be_bytes(spliced[offset..offset + 4].try_into().unwrap()) as usize;
            let typ = spliced[offset + 4..offset + 8].to_vec();
            let end = offset + len;
            order.push((typ, offset + 8, end));
            offset = end;
        }
        let types: Vec<&[u8]> = order.iter().map(|(t, _, _)| t.as_slice()).collect();
        assert_eq!(
            types,
            [b"ftyp" as &[u8], b"jp2h", b"uuid", b"jp2c"],
            "XMP uuid box must sit between jp2h and jp2c, got {types:?}"
        );
        let (_, payload_start, payload_end) = order[2].clone();
        let payload = &spliced[payload_start..payload_end];
        assert_eq!(
            &payload[..16],
            &crate::input::JPEG2000_XMP_UUID,
            "uuid box must carry the standard XMP UUID"
        );
        // payload = UUID(16) + 3 bytes packet + 13 NUL padding = 32 bytes.
        assert_eq!(payload.len(), 32, "payload must be 16-byte aligned");
        assert_eq!(&payload[16..19], b"abc");
        assert!(payload[19..].iter().all(|&b| b == 0), "padding must be NUL");

        // And the production extractor strips the padding again.
        assert_eq!(
            crate::input::extract_jpeg2000_xmp_packet(&spliced).unwrap(),
            odd_packet
        );
    }

    /// Re-splicing replaces (never duplicates) the XMP box, and the result is
    /// deterministic regardless of how many times it is applied.
    #[test]
    fn jp2_xmp_splice_is_idempotent_and_deterministic() {
        let dir = test_dir("jp2_xmp_idempotent");
        let path = dir.path().join("base.jp2");
        let rgb = vec![9u8, 9, 9, 0, 255, 0, 0, 0, 255, 42, 42, 42];
        write_rgb8_jp2(&path, 2, 2, &rgb).unwrap();
        let plain = std::fs::read(&path).unwrap();

        let first = jp2_insert_xmp_uuid_box(&plain, "packet-one").unwrap();
        let second = jp2_insert_xmp_uuid_box(&first, "packet-two").unwrap();
        assert_eq!(
            crate::input::extract_jpeg2000_xmp_packet(&second).unwrap(),
            "packet-two",
            "re-splice must replace the packet"
        );
        let again = jp2_insert_xmp_uuid_box(&first, "packet-two").unwrap();
        assert_eq!(second, again, "splice must be deterministic");

        // Even-length packet (16 bytes): no padding, still round-trips.
        let even = jp2_insert_xmp_uuid_box(&plain, "0123456789abcdef").unwrap();
        assert_eq!(
            crate::input::extract_jpeg2000_xmp_packet(&even).unwrap(),
            "0123456789abcdef"
        );
    }

    /// No XMP requested: the `_with_xmp` entry points must stay byte-identical
    /// to the historical writers (the splice must never touch that path).
    #[test]
    fn jp2_without_xmp_is_byte_identical_to_legacy_writer() {
        let dir = test_dir("jp2_no_xmp");
        let w = 6u32;
        let h = 4u32;
        let rgb: Vec<u8> = (0..(w * h * 3) as usize)
            .map(|i| (i * 29 % 253) as u8)
            .collect();
        let legacy = dir.path().join("legacy.jp2");
        let with_none = dir.path().join("none.jp2");
        write_rgb8_jp2(&legacy, w, h, &rgb).unwrap();
        write_rgb8_jp2_with_xmp(&with_none, w, h, &rgb, None).unwrap();
        assert_eq!(
            std::fs::read(&legacy).unwrap(),
            std::fs::read(&with_none).unwrap(),
            "None XMP must keep the legacy byte stream"
        );

        let rgb16: Vec<u16> = (0..(w * h * 3) as usize)
            .map(|i| (i * 31 % 65536) as u16)
            .collect();
        let legacy16 = dir.path().join("legacy16.jp2");
        let none16 = dir.path().join("none16.jp2");
        write_rgb16_jp2(&legacy16, w, h, &rgb16).unwrap();
        write_rgb16_jp2_with_xmp(&none16, w, h, &rgb16, None).unwrap();
        assert_eq!(
            std::fs::read(&legacy16).unwrap(),
            std::fs::read(&none16).unwrap()
        );
    }

    /// Malformed inputs are rejected instead of silently spliced.
    #[test]
    fn jp2_xmp_splice_rejects_bad_input() {
        assert!(jp2_insert_xmp_uuid_box(b"not a jp2", "x").is_err());
        assert!(jp2_insert_xmp_uuid_box(JP2_SIGNATURE, "x").is_err());
        // Empty packet is a programming error, rejected up front.
        let dir = test_dir("jp2_xmp_reject");
        let path = dir.path().join("base.jp2");
        write_rgb8_jp2(&path, 1, 1, &[1, 2, 3]).unwrap();
        let plain = std::fs::read(&path).unwrap();
        assert!(jp2_insert_xmp_uuid_box(&plain, "").is_err());
    }
}
