use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::render::TiledOutput as _;
use anyhow::Context as _;
use image::DynamicImage;
use memmap2::Mmap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeepZoomTileFormat {
    Jpeg,
    Png,
}

impl DeepZoomTileFormat {
    fn ext(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeepZoomExportOptions {
    pub tile_size: u32,
    pub format: DeepZoomTileFormat,
    pub jpeg_quality: u8,
    pub resume: bool,
    pub checkpoint_every_tiles: u32,
    #[serde(default)]
    pub clean_on_mismatch: bool,
    #[cfg(test)]
    #[serde(skip)]
    pub stop_after_tiles: Option<u32>,
}

impl Default for DeepZoomExportOptions {
    fn default() -> Self {
        Self {
            tile_size: 256,
            format: DeepZoomTileFormat::Jpeg,
            jpeg_quality: 90,
            resume: true,
            checkpoint_every_tiles: 64,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeepZoomLevelManifestV1 {
    pub level: u32,
    pub width: u32,
    pub height: u32,
    pub tiles_x: u32,
    pub tiles_y: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeepZoomManifestV1 {
    pub version: u32,
    pub layout: String,
    pub tile_size: u32,
    pub overlap: u32,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub path_template: String,
    pub levels: Vec<DeepZoomLevelManifestV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DeepZoomCheckpointV1 {
    version: u32,
    input_sha256: String,
    tile_size: u32,
    format: DeepZoomTileFormat,
    jpeg_quality: u8,
    completed_tiles: Vec<String>,
}

fn checkpoint_path(out_dir: &Path) -> PathBuf {
    out_dir.join("deepzoom_state.json")
}

fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    let tmp = reserve_unique_tmp_path(path)?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .open(&tmp)
        .with_context(|| format!("open {}", tmp.display()))?;
    f.write_all(bytes)
        .with_context(|| format!("write {}", tmp.display()))?;
    f.sync_all()
        .with_context(|| format!("sync {}", tmp.display()))?;
    drop(f);
    std::fs::rename(&tmp, path).with_context(|| format!("commit {}", path.display()))?;
    Ok(())
}

/// Reserve a unique sibling temp path by creating it exclusively.
///
/// The create-new check and the reservation happen in one atomic filesystem
/// step, so two racing callers can never observe the same available name
/// (the previous exists()-then-write pattern had a TOCTOU window).
fn reserve_unique_tmp_path(path: &Path) -> anyhow::Result<PathBuf> {
    let pid = std::process::id();
    let tid = format!("{:?}", std::thread::current().id());
    for n in 0u32.. {
        let ext = format!("tmp.{pid}.{tid}.{n}").replace(['(', ')', ' '], "_");
        let p = path.with_extension(ext);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
        {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("create {}", p.display())),
        }
    }
    unreachable!()
}

fn tile_rel(level: u32, tx: u32, ty: u32, fmt: DeepZoomTileFormat) -> String {
    format!("tiles/{level}/{tx}_{ty}.{}", fmt.ext())
}

fn manifest_path(out_dir: &Path) -> PathBuf {
    out_dir.join("manifest.json")
}

fn load_manifest(path: &Path) -> anyhow::Result<Option<DeepZoomManifestV1>> {
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let mf: DeepZoomManifestV1 =
        serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
    Ok(Some(mf))
}

fn is_manifest_compatible(
    mf: &DeepZoomManifestV1,
    width: u32,
    height: u32,
    tile_size: u32,
    fmt: DeepZoomTileFormat,
) -> bool {
    mf.version == 1
        // kept: schema identifier of exported manifests.
        && mf.layout == "aurastitch-deepzoom-v1"
        && mf.width == width
        && mf.height == height
        && mf.tile_size == tile_size
        && mf.overlap == 0
        && mf.format == fmt.ext()
        && mf.path_template == format!("tiles/{{level}}/{{x}}_{{y}}.{}", fmt.ext())
}

fn dims_for_level(dims_full_to_small: &[(u32, u32)], max_level: u32, level: u32) -> (u32, u32) {
    let idx = (max_level.saturating_sub(level)) as usize;
    dims_full_to_small.get(idx).copied().unwrap_or((1, 1))
}

fn scan_existing_tiles(
    tiles_root: &Path,
    max_level: u32,
    dims_full_to_small: &[(u32, u32)],
    tile_size: u32,
    fmt: DeepZoomTileFormat,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let ext = fmt.ext();
    for level in 0..=max_level {
        let dir = tiles_root.join(level.to_string());
        if !dir.is_dir() {
            continue;
        }
        let (lw, lh) = dims_for_level(dims_full_to_small, max_level, level);
        let tiles_x = lw.div_ceil(tile_size).max(1);
        let tiles_y = lh.div_ceil(tile_size).max(1);
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for e in rd.filter_map(Result::ok) {
            let p = e.path();
            if !p.is_file() {
                continue;
            }
            if p.extension().and_then(|s| s.to_str()) != Some(ext) {
                continue;
            }
            let stem = match p.file_stem().and_then(|s| s.to_str()) {
                Some(s) => s,
                None => continue,
            };
            let (sx, sy) = match stem.split_once('_') {
                Some(v) => v,
                None => continue,
            };
            let tx: u32 = match sx.parse() {
                Ok(v) => v,
                Err(_) => continue,
            };
            let ty: u32 = match sy.parse() {
                Ok(v) => v,
                Err(_) => continue,
            };
            if tx >= tiles_x || ty >= tiles_y {
                continue;
            }
            let tw = (lw - tx.saturating_mul(tile_size)).min(tile_size);
            let th = (lh - ty.saturating_mul(tile_size)).min(tile_size);
            if !tile_file_is_valid(&p, tw, th) {
                continue;
            }
            out.insert(tile_rel(level, tx, ty, fmt));
        }
    }
    out
}

fn expected_tile_dimensions_for_rel(
    rel: &str,
    max_level: u32,
    dims_full_to_small: &[(u32, u32)],
    tile_size: u32,
    fmt: DeepZoomTileFormat,
) -> Option<(u32, u32)> {
    let rel = rel.strip_prefix("tiles/")?;
    let (level_s, file) = rel.split_once('/')?;
    let level: u32 = level_s.parse().ok()?;
    if level > max_level || !file.ends_with(fmt.ext()) {
        return None;
    }
    let stem = file.strip_suffix(&format!(".{}", fmt.ext()))?;
    let (tx_s, ty_s) = stem.split_once('_')?;
    let tx: u32 = tx_s.parse().ok()?;
    let ty: u32 = ty_s.parse().ok()?;
    let (lw, lh) = dims_for_level(dims_full_to_small, max_level, level);
    let tiles_x = lw.div_ceil(tile_size).max(1);
    let tiles_y = lh.div_ceil(tile_size).max(1);
    if tx >= tiles_x || ty >= tiles_y {
        return None;
    }
    Some((
        (lw - tx.saturating_mul(tile_size)).min(tile_size),
        (lh - ty.saturating_mul(tile_size)).min(tile_size),
    ))
}

fn tile_file_is_valid(path: &Path, width: u32, height: u32) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    if std::fs::metadata(path)
        .map(|m| m.len() == 0)
        .unwrap_or(true)
    {
        return false;
    }
    match image::open(path) {
        Ok(img) => img.width() == width && img.height() == height,
        Err(_) => false,
    }
}

fn cleanup_tmp_level_files(out_dir: &Path) {
    let rd = match std::fs::read_dir(out_dir) {
        Ok(rd) => rd,
        Err(_) => return,
    };
    for e in rd.filter_map(Result::ok) {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let name = match p.file_name().and_then(|s| s.to_str()) {
            Some(s) => s,
            None => continue,
        };
        if name.starts_with("deepzoom_level_") && name.ends_with("_rgba8.raw") {
            let _ = std::fs::remove_file(&p);
        }
    }
}

fn filter_completed_by_existing_files(
    out_dir: &Path,
    completed: &mut BTreeSet<String>,
    max_level: u32,
    dims_full_to_small: &[(u32, u32)],
    tile_size: u32,
    fmt: DeepZoomTileFormat,
) {
    completed.retain(|rel| {
        let p = out_dir.join(rel);
        let Some((tw, th)) =
            expected_tile_dimensions_for_rel(rel, max_level, dims_full_to_small, tile_size, fmt)
        else {
            return false;
        };
        p.is_file() && tile_file_is_valid(&p, tw, th)
    });
}

fn save_checkpoint(path: &Path, ck: &DeepZoomCheckpointV1) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(ck)
        .with_context(|| format!("serialize checkpoint {}", path.display()))?;
    write_atomic(path, &bytes).with_context(|| format!("write checkpoint {}", path.display()))?;
    Ok(())
}

fn load_checkpoint(path: &Path) -> anyhow::Result<Option<DeepZoomCheckpointV1>> {
    if !path.is_file() {
        return Ok(None);
    }
    let bytes =
        std::fs::read(path).with_context(|| format!("read checkpoint {}", path.display()))?;
    let ck: DeepZoomCheckpointV1 = serde_json::from_slice(&bytes)
        .with_context(|| format!("parse checkpoint {}", path.display()))?;
    Ok(Some(ck))
}

fn image_hash_sha256(img: &DynamicImage) -> String {
    use sha2::Digest as _;
    let rgba = img.to_rgba8();
    let mut h = sha2::Sha256::new();
    h.update(rgba.width().to_le_bytes());
    h.update(rgba.height().to_le_bytes());
    h.update(rgba.as_raw());
    hex::encode(h.finalize())
}

fn rgba8_raw_hash_sha256(path: &Path, expected_len: u64) -> anyhow::Result<String> {
    use sha2::Digest as _;
    let mut f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let md = f
        .metadata()
        .with_context(|| format!("stat {}", path.display()))?;
    if md.len() != expected_len {
        anyhow::bail!(
            "rgba8 raw length mismatch for {}: got {} expected {}",
            path.display(),
            md.len(),
            expected_len
        );
    }

    let mut h = sha2::Sha256::new();
    // kept: part of stored fingerprints (the old name is part of the value).
    h.update(b"aurastitch-deepzoom-raw-v1");
    h.update(expected_len.to_le_bytes());

    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut f, &mut buf)
            .with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }

    Ok(hex::encode(h.finalize()))
}

fn extract_rect_rgba8(
    src: &[u8],
    src_w: u32,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
) -> anyhow::Result<Vec<u8>> {
    let src_w_us = src_w as usize;
    let x0_us = x0 as usize;
    let y0_us = y0 as usize;
    let w_us = w as usize;
    let h_us = h as usize;
    let row_bytes = w_us.saturating_mul(4);
    let stride = src_w_us.saturating_mul(4);
    let mut out = vec![0u8; row_bytes.saturating_mul(h_us)];
    for row in 0..h_us {
        let src_off = (y0_us + row)
            .saturating_mul(stride)
            .saturating_add(x0_us.saturating_mul(4));
        let dst_off = row.saturating_mul(row_bytes);
        out[dst_off..dst_off + row_bytes].copy_from_slice(&src[src_off..src_off + row_bytes]);
    }
    Ok(out)
}

fn downsample_tile_box_2x_rgba8(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_x0: u32,
    dst_y0: u32,
    dst_w: u32,
    dst_h: u32,
) -> anyhow::Result<Vec<u8>> {
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let sw = src_w as u64;
    let sh = src_h as u64;
    for dy in 0..dst_h {
        for dx in 0..dst_w {
            let sx0 = (dst_x0 as u64 + dx as u64) * 2;
            let sy0 = (dst_y0 as u64 + dy as u64) * 2;

            let sx1 = (sx0 + 1).min(sw.saturating_sub(1));
            let sy1 = (sy0 + 1).min(sh.saturating_sub(1));
            let sx0 = sx0.min(sw.saturating_sub(1));
            let sy0 = sy0.min(sh.saturating_sub(1));

            let idx00 = ((sy0 * sw) + sx0) * 4;
            let idx10 = ((sy0 * sw) + sx1) * 4;
            let idx01 = ((sy1 * sw) + sx0) * 4;
            let idx11 = ((sy1 * sw) + sx1) * 4;

            let i00 = idx00 as usize;
            let i10 = idx10 as usize;
            let i01 = idx01 as usize;
            let i11 = idx11 as usize;

            let di = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
            for c in 0..4 {
                let s = (src[i00 + c] as u16)
                    + (src[i10 + c] as u16)
                    + (src[i01 + c] as u16)
                    + (src[i11 + c] as u16);
                out[di + c] = ((s + 2) / 4) as u8;
            }
        }
    }
    Ok(out)
}

/// Out-of-core deep-zoom export from an on-disk raw RGBA8 buffer.
///
/// The input file is expected to contain tightly-packed RGBA8 pixels in row-major order.
///
/// Notes:
/// - This implementation uses a simple 2x box filter between pyramid levels.
/// - The resume fingerprint is a full-file SHA-256 of the raw input
///   (deterministic; middle bytes are included).
pub fn export_deep_zoom_from_rgba8_raw(
    rgba8_raw_path: &Path,
    width: u32,
    height: u32,
    out_dir: &Path,
    options: &DeepZoomExportOptions,
) -> anyhow::Result<DeepZoomManifestV1> {
    if width == 0 || height == 0 {
        anyhow::bail!("rgba8 raw dimensions must be non-zero");
    }
    let tile_size = options.tile_size.max(1);
    std::fs::create_dir_all(out_dir).with_context(|| format!("create {}", out_dir.display()))?;
    let tiles_root = out_dir.join("tiles");
    std::fs::create_dir_all(&tiles_root)
        .with_context(|| format!("create {}", tiles_root.display()))?;

    let expected_len = (width as u64)
        .checked_mul(height as u64)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("rgba8 raw length overflow"))?;
    let input_sha256 = rgba8_raw_hash_sha256(rgba8_raw_path, expected_len)?;

    let f = crate::input_guard::open_regular_file(rgba8_raw_path)
        .with_context(|| format!("open {}", rgba8_raw_path.display()))?;
    // SAFETY: the raw file is this export's own scratch output, which nothing
    // changes or truncates while the tiles are written.
    let mmap =
        unsafe { Mmap::map(&f) }.with_context(|| format!("mmap {}", rgba8_raw_path.display()))?;
    if mmap.len() as u64 != expected_len {
        anyhow::bail!(
            "rgba8 raw length mismatch after mmap for {}: got {} expected {}",
            rgba8_raw_path.display(),
            mmap.len(),
            expected_len
        );
    }

    let ck_path = checkpoint_path(out_dir);
    let mut completed = BTreeSet::new();
    let dims_full_to_small = pyramid_levels_full_to_small(width, height);
    let max_level = (dims_full_to_small.len() - 1) as u32;

    // Fresh export: clean any previous output for determinism.
    if !options.resume {
        let _ = std::fs::remove_dir_all(&tiles_root);
        std::fs::create_dir_all(&tiles_root)
            .with_context(|| format!("recreate {}", tiles_root.display()))?;
        let _ = std::fs::remove_file(manifest_path(out_dir));
        let _ = std::fs::remove_file(&ck_path);
        cleanup_tmp_level_files(out_dir);
    }

    // Integrity check: refuse to resume into an incompatible existing export.
    if options.resume {
        let mf_path = manifest_path(out_dir);
        if let Some(mf) = load_manifest(&mf_path)? {
            if !is_manifest_compatible(&mf, width, height, tile_size, options.format) {
                if options.clean_on_mismatch {
                    let _ = std::fs::remove_dir_all(&tiles_root);
                    let _ = std::fs::remove_file(&mf_path);
                    let _ = std::fs::remove_file(&ck_path);
                    std::fs::create_dir_all(&tiles_root)
                        .with_context(|| format!("recreate {}", tiles_root.display()))?;
                    cleanup_tmp_level_files(out_dir);
                } else {
                    anyhow::bail!(
                        "refusing to resume deep-zoom export into incompatible output at {}",
                        out_dir.display()
                    );
                }
            }
        }
    }

    if options.resume {
        if let Some(ck) = load_checkpoint(&ck_path)? {
            let compatible = ck.version == 1
                && ck.input_sha256 == input_sha256
                && ck.tile_size == tile_size
                && ck.format == options.format
                && ck.jpeg_quality == options.jpeg_quality;
            if compatible {
                completed = ck.completed_tiles.into_iter().collect();
                // Integrity check: don't trust the checkpoint blindly.
                filter_completed_by_existing_files(
                    out_dir,
                    &mut completed,
                    max_level,
                    &dims_full_to_small,
                    tile_size,
                    options.format,
                );
            } else if options.clean_on_mismatch {
                let _ = std::fs::remove_dir_all(&tiles_root);
                std::fs::create_dir_all(&tiles_root)
                    .with_context(|| format!("recreate {}", tiles_root.display()))?;
                let _ = std::fs::remove_file(&ck_path);
                cleanup_tmp_level_files(out_dir);
            } else {
                anyhow::bail!(
                    "refusing to resume deep-zoom export with incompatible checkpoint at {}",
                    ck_path.display()
                );
            }
        } else {
            // Resumable export: infer completion from existing tiles, even if the checkpoint
            // was deleted after a previous run.
            completed = scan_existing_tiles(
                &tiles_root,
                max_level,
                &dims_full_to_small,
                tile_size,
                options.format,
            );
        }
    } else {
        let _ = std::fs::remove_file(&ck_path);
    }

    let mut wrote_tiles = 0u32;
    let mut cur_w = width;
    let mut cur_h = height;
    let mut cur_tmp: Option<(crate::render::MemmapTiledOutput, PathBuf)> = None;

    for (level_from_top, (lw, lh)) in dims_full_to_small.iter().copied().enumerate() {
        let level = max_level.saturating_sub(level_from_top as u32);

        // Current level buffer.
        if cur_w != lw || cur_h != lh {
            anyhow::bail!(
                "internal deepzoom: level dims mismatch (have {cur_w}x{cur_h} expected {lw}x{lh})"
            );
        }
        let cur_slice: &[u8] = if let Some((tmp, _)) = cur_tmp.as_ref() {
            tmp.as_rgba8_slice()
                .map_err(|e| anyhow::anyhow!(e.to_string()))?
        } else {
            mmap.as_ref()
        };

        let level_dir = tiles_root.join(level.to_string());
        std::fs::create_dir_all(&level_dir)
            .with_context(|| format!("create {}", level_dir.display()))?;
        let tiles_x = lw.div_ceil(tile_size).max(1);
        let tiles_y = lh.div_ceil(tile_size).max(1);

        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                let rel = tile_rel(level, tx, ty, options.format);
                if completed.contains(&rel) {
                    continue;
                }
                let x0 = tx.saturating_mul(tile_size);
                let y0 = ty.saturating_mul(tile_size);
                let tw = (lw - x0).min(tile_size);
                let th = (lh - y0).min(tile_size);
                let tile_rgba = extract_rect_rgba8(cur_slice, lw, x0, y0, tw, th)?;
                let out_path = out_dir.join(&rel);
                let tmp_path = reserve_unique_tmp_path(&out_path)?;

                match options.format {
                    DeepZoomTileFormat::Png => {
                        crate::export::formats::png::write_rgba8_png(&tmp_path, tw, th, &tile_rgba)
                            .with_context(|| format!("write {}", tmp_path.display()))?;
                    }
                    DeepZoomTileFormat::Jpeg => {
                        let rgb = {
                            let px = tile_rgba.len() / 4;
                            let mut rgb = vec![0u8; px * 3];
                            for i in 0..px {
                                rgb[i * 3] = tile_rgba[i * 4];
                                rgb[i * 3 + 1] = tile_rgba[i * 4 + 1];
                                rgb[i * 3 + 2] = tile_rgba[i * 4 + 2];
                            }
                            rgb
                        };
                        crate::export::formats::jpeg::write_rgb8_jpeg(
                            &tmp_path,
                            tw,
                            th,
                            &rgb,
                            crate::export::options::JpegOptions {
                                quality: options.jpeg_quality,
                                ..Default::default()
                            },
                        )
                        .with_context(|| format!("write {}", tmp_path.display()))?;
                    }
                }
                std::fs::rename(&tmp_path, &out_path)
                    .with_context(|| format!("commit {}", out_path.display()))?;

                completed.insert(rel);
                wrote_tiles = wrote_tiles.saturating_add(1);

                if options.checkpoint_every_tiles.max(1) == 1
                    || wrote_tiles.is_multiple_of(options.checkpoint_every_tiles.max(1))
                {
                    let mut ck = DeepZoomCheckpointV1 {
                        version: 1,
                        input_sha256: input_sha256.clone(),
                        tile_size,
                        format: options.format,
                        jpeg_quality: options.jpeg_quality,
                        completed_tiles: completed.iter().cloned().collect(),
                    };
                    ck.completed_tiles.sort();
                    save_checkpoint(&ck_path, &ck)?;
                }

                #[cfg(test)]
                {
                    if options.stop_after_tiles.is_some_and(|n| wrote_tiles >= n) {
                        let mut ck = DeepZoomCheckpointV1 {
                            version: 1,
                            input_sha256: input_sha256.clone(),
                            tile_size,
                            format: options.format,
                            jpeg_quality: options.jpeg_quality,
                            completed_tiles: completed.iter().cloned().collect(),
                        };
                        ck.completed_tiles.sort();
                        save_checkpoint(&ck_path, &ck)?;
                        anyhow::bail!("simulated interrupt");
                    }
                }
            }
        }

        // Prepare next level.
        if level > 0 {
            let next_w = lw.div_ceil(2).max(1);
            let next_h = lh.div_ceil(2).max(1);
            let tmp_path = out_dir.join(format!("deepzoom_level_{level}_rgba8.raw"));
            let mut next = crate::render::MemmapTiledOutput::new(tmp_path.clone());
            next.init(next_w, next_h)
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;

            // Downsample tile-by-tile into the next level.
            let tiles_x = next_w.div_ceil(tile_size).max(1);
            let tiles_y = next_h.div_ceil(tile_size).max(1);
            for ty in 0..tiles_y {
                for tx in 0..tiles_x {
                    let x0 = tx.saturating_mul(tile_size);
                    let y0 = ty.saturating_mul(tile_size);
                    let tw = (next_w - x0).min(tile_size);
                    let th = (next_h - y0).min(tile_size);
                    let buf = downsample_tile_box_2x_rgba8(cur_slice, lw, lh, x0, y0, tw, th)?;
                    next.write_tile_rgba8(x0, y0, tw, th, &buf)
                        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                }
            }
            next.flush().map_err(|e| anyhow::anyhow!(e.to_string()))?;

            // Drop previous tmp (if any) before switching.
            if let Some((_old, old_path)) = cur_tmp.take() {
                let _ = std::fs::remove_file(old_path);
            }
            cur_tmp = Some((next, tmp_path));
            cur_w = next_w;
            cur_h = next_h;
        }
    }

    let mut manifest_levels = Vec::new();
    for (i, (lw, lh)) in dims_full_to_small.iter().rev().copied().enumerate() {
        manifest_levels.push(DeepZoomLevelManifestV1 {
            level: i as u32,
            width: lw,
            height: lh,
            tiles_x: lw.div_ceil(tile_size).max(1),
            tiles_y: lh.div_ceil(tile_size).max(1),
        });
    }

    let manifest = DeepZoomManifestV1 {
        version: 1,
        layout: "aurastitch-deepzoom-v1".to_string(),
        tile_size,
        overlap: 0,
        format: options.format.ext().to_string(),
        width,
        height,
        path_template: format!("tiles/{{level}}/{{x}}_{{y}}.{}", options.format.ext()),
        levels: manifest_levels,
    };
    let mf_path = manifest_path(out_dir);
    let bytes = serde_json::to_vec_pretty(&manifest)
        .with_context(|| format!("serialize {}", mf_path.display()))?;
    write_atomic(&mf_path, &bytes).with_context(|| format!("write {}", mf_path.display()))?;

    // Clean up.
    let _ = std::fs::remove_file(&ck_path);
    if let Some((_tmp, tmp_path)) = cur_tmp.take() {
        let _ = std::fs::remove_file(tmp_path);
    }
    Ok(manifest)
}

fn pyramid_levels_full_to_small(w: u32, h: u32) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut cw = w.max(1);
    let mut ch = h.max(1);
    out.push((cw, ch));
    while cw > 1 || ch > 1 {
        cw = cw.div_ceil(2).max(1);
        ch = ch.div_ceil(2).max(1);
        out.push((cw, ch));
    }
    out
}

pub fn export_deep_zoom_from_image(
    image: &DynamicImage,
    out_dir: &Path,
    options: &DeepZoomExportOptions,
) -> anyhow::Result<DeepZoomManifestV1> {
    let tile_size = options.tile_size.max(1);
    std::fs::create_dir_all(out_dir).with_context(|| format!("create {}", out_dir.display()))?;
    let tiles_root = out_dir.join("tiles");
    std::fs::create_dir_all(&tiles_root)
        .with_context(|| format!("create {}", tiles_root.display()))?;

    let input_sha256 = image_hash_sha256(image);
    let ck_path = checkpoint_path(out_dir);
    let dims_full_to_small = pyramid_levels_full_to_small(image.width(), image.height());
    let max_level = (dims_full_to_small.len() - 1) as u32;

    // Fresh export: clean any previous output for determinism.
    if !options.resume {
        let _ = std::fs::remove_dir_all(&tiles_root);
        std::fs::create_dir_all(&tiles_root)
            .with_context(|| format!("recreate {}", tiles_root.display()))?;
        let _ = std::fs::remove_file(manifest_path(out_dir));
        let _ = std::fs::remove_file(&ck_path);
        cleanup_tmp_level_files(out_dir);
    }

    // Integrity check: refuse to resume into an incompatible existing export.
    if options.resume {
        let mf_path = manifest_path(out_dir);
        if let Some(mf) = load_manifest(&mf_path)? {
            if !is_manifest_compatible(
                &mf,
                image.width(),
                image.height(),
                tile_size,
                options.format,
            ) {
                if options.clean_on_mismatch {
                    let _ = std::fs::remove_dir_all(&tiles_root);
                    let _ = std::fs::remove_file(&mf_path);
                    let _ = std::fs::remove_file(&ck_path);
                    std::fs::create_dir_all(&tiles_root)
                        .with_context(|| format!("recreate {}", tiles_root.display()))?;
                    cleanup_tmp_level_files(out_dir);
                } else {
                    anyhow::bail!(
                        "refusing to resume deep-zoom export into incompatible output at {}",
                        out_dir.display()
                    );
                }
            }
        }
    }

    let mut completed = BTreeSet::new();
    if options.resume {
        if let Some(ck) = load_checkpoint(&ck_path)? {
            let compatible = ck.version == 1
                && ck.input_sha256 == input_sha256
                && ck.tile_size == tile_size
                && ck.format == options.format
                && ck.jpeg_quality == options.jpeg_quality;
            if compatible {
                completed = ck.completed_tiles.into_iter().collect();
                // Integrity check: don't trust the checkpoint blindly.
                filter_completed_by_existing_files(
                    out_dir,
                    &mut completed,
                    max_level,
                    &dims_full_to_small,
                    tile_size,
                    options.format,
                );
            } else if options.clean_on_mismatch {
                let _ = std::fs::remove_dir_all(&tiles_root);
                std::fs::create_dir_all(&tiles_root)
                    .with_context(|| format!("recreate {}", tiles_root.display()))?;
                let _ = std::fs::remove_file(&ck_path);
                cleanup_tmp_level_files(out_dir);
            } else {
                anyhow::bail!(
                    "refusing to resume deep-zoom export with incompatible checkpoint at {}",
                    ck_path.display()
                );
            }
        } else {
            // Resumable export: infer completion from existing tiles, even if the checkpoint
            // was deleted after a previous run.
            completed = scan_existing_tiles(
                &tiles_root,
                max_level,
                &dims_full_to_small,
                tile_size,
                options.format,
            );
        }
    } else {
        let _ = std::fs::remove_file(&ck_path);
    }

    let mut current = image.to_rgba8();
    let mut wrote_tiles = 0u32;

    for (level_from_top, (lw, lh)) in dims_full_to_small.iter().copied().enumerate() {
        let level = max_level.saturating_sub(level_from_top as u32);
        let level_dir = tiles_root.join(level.to_string());
        std::fs::create_dir_all(&level_dir)
            .with_context(|| format!("create {}", level_dir.display()))?;

        let tiles_x = lw.div_ceil(tile_size).max(1);
        let tiles_y = lh.div_ceil(tile_size).max(1);
        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                let rel = tile_rel(level, tx, ty, options.format);
                if completed.contains(&rel) {
                    continue;
                }

                let x0 = tx.saturating_mul(tile_size);
                let y0 = ty.saturating_mul(tile_size);
                let tw = (lw - x0).min(tile_size);
                let th = (lh - y0).min(tile_size);
                let tile = image::imageops::crop_imm(&current, x0, y0, tw, th).to_image();
                let out_path = out_dir.join(&rel);
                let tmp_path = reserve_unique_tmp_path(&out_path)?;

                match options.format {
                    DeepZoomTileFormat::Png => {
                        tile.save_with_format(&tmp_path, image::ImageFormat::Png)
                            .with_context(|| format!("write {}", tmp_path.display()))?;
                    }
                    DeepZoomTileFormat::Jpeg => {
                        let rgb = DynamicImage::ImageRgba8(tile).to_rgb8();
                        crate::export::formats::jpeg::write_rgb8_jpeg(
                            &tmp_path,
                            rgb.width(),
                            rgb.height(),
                            rgb.as_raw(),
                            crate::export::options::JpegOptions {
                                quality: options.jpeg_quality,
                                ..Default::default()
                            },
                        )
                        .with_context(|| format!("write {}", tmp_path.display()))?;
                    }
                }
                std::fs::rename(&tmp_path, &out_path)
                    .with_context(|| format!("commit {}", out_path.display()))?;

                completed.insert(rel);
                wrote_tiles = wrote_tiles.saturating_add(1);

                if options.checkpoint_every_tiles.max(1) == 1
                    || wrote_tiles.is_multiple_of(options.checkpoint_every_tiles.max(1))
                {
                    let mut ck = DeepZoomCheckpointV1 {
                        version: 1,
                        input_sha256: input_sha256.clone(),
                        tile_size,
                        format: options.format,
                        jpeg_quality: options.jpeg_quality,
                        completed_tiles: completed.iter().cloned().collect(),
                    };
                    ck.completed_tiles.sort();
                    save_checkpoint(&ck_path, &ck)?;
                }

                #[cfg(test)]
                {
                    if options.stop_after_tiles.is_some_and(|n| wrote_tiles >= n) {
                        let mut ck = DeepZoomCheckpointV1 {
                            version: 1,
                            input_sha256: input_sha256.clone(),
                            tile_size,
                            format: options.format,
                            jpeg_quality: options.jpeg_quality,
                            completed_tiles: completed.iter().cloned().collect(),
                        };
                        ck.completed_tiles.sort();
                        save_checkpoint(&ck_path, &ck)?;
                        anyhow::bail!("simulated interrupt");
                    }
                }
            }
        }

        if level > 0 {
            // Downsample with the same 2x box filter as the raw path so both
            // entry points produce identical pyramid pixels for identical input.
            let next_w = lw.div_ceil(2).max(1);
            let next_h = lh.div_ceil(2).max(1);
            let (cur_w, cur_h) = (current.width(), current.height());
            let buf =
                downsample_tile_box_2x_rgba8(current.as_raw(), cur_w, cur_h, 0, 0, next_w, next_h)?;
            current = image::RgbaImage::from_raw(next_w, next_h, buf)
                .ok_or_else(|| anyhow::anyhow!("internal deepzoom: level buffer size mismatch"))?;
        }
    }

    let mut manifest_levels = Vec::new();
    for (i, (lw, lh)) in dims_full_to_small.iter().rev().copied().enumerate() {
        manifest_levels.push(DeepZoomLevelManifestV1 {
            level: i as u32,
            width: lw,
            height: lh,
            tiles_x: lw.div_ceil(tile_size).max(1),
            tiles_y: lh.div_ceil(tile_size).max(1),
        });
    }

    let manifest = DeepZoomManifestV1 {
        version: 1,
        layout: "aurastitch-deepzoom-v1".to_string(),
        tile_size,
        overlap: 0,
        format: options.format.ext().to_string(),
        width: image.width(),
        height: image.height(),
        path_template: format!("tiles/{{level}}/{{x}}_{{y}}.{}", options.format.ext()),
        levels: manifest_levels,
    };
    let mf_path = manifest_path(out_dir);
    let bytes = serde_json::to_vec_pretty(&manifest)
        .with_context(|| format!("serialize {}", mf_path.display()))?;
    write_atomic(&mf_path, &bytes).with_context(|| format!("write {}", mf_path.display()))?;

    let _ = std::fs::remove_file(&ck_path);
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_image() -> DynamicImage {
        let mut img = image::RgbaImage::new(16, 8);
        for y in 0..8 {
            for x in 0..16 {
                img.put_pixel(
                    x,
                    y,
                    image::Rgba([x as u8 * 7, y as u8 * 17, (x + y) as u8 * 9, 255]),
                );
            }
        }
        DynamicImage::ImageRgba8(img)
    }

    #[test]
    fn deepzoom_manifest_is_deterministic() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("dz");
        let opts = DeepZoomExportOptions {
            tile_size: 8,
            format: DeepZoomTileFormat::Png,
            jpeg_quality: 90,
            resume: false,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: None,
        };
        let _ = export_deep_zoom_from_image(&test_image(), &out, &opts).unwrap();
        let got = std::fs::read_to_string(out.join("manifest.json")).unwrap();
        let expected = r#"{
  "version": 1,
  "layout": "aurastitch-deepzoom-v1",
  "tile_size": 8,
  "overlap": 0,
  "format": "png",
  "width": 16,
  "height": 8,
  "path_template": "tiles/{level}/{x}_{y}.png",
  "levels": [
    {
      "level": 0,
      "width": 1,
      "height": 1,
      "tiles_x": 1,
      "tiles_y": 1
    },
    {
      "level": 1,
      "width": 2,
      "height": 1,
      "tiles_x": 1,
      "tiles_y": 1
    },
    {
      "level": 2,
      "width": 4,
      "height": 2,
      "tiles_x": 1,
      "tiles_y": 1
    },
    {
      "level": 3,
      "width": 8,
      "height": 4,
      "tiles_x": 1,
      "tiles_y": 1
    },
    {
      "level": 4,
      "width": 16,
      "height": 8,
      "tiles_x": 2,
      "tiles_y": 1
    }
  ]
}"#;
        assert_eq!(got, expected);
    }

    #[test]
    fn deepzoom_resume_matches_uninterrupted_output() {
        let img = test_image();
        let dir = tempfile::tempdir().unwrap();
        let full_dir = dir.path().join("full");
        let resume_dir = dir.path().join("resume");

        let opts_full = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Jpeg,
            jpeg_quality: 85,
            resume: false,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: None,
        };
        export_deep_zoom_from_image(&img, &full_dir, &opts_full).unwrap();

        let opts_interrupt = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Jpeg,
            jpeg_quality: 85,
            resume: true,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: Some(3),
        };
        let err = export_deep_zoom_from_image(&img, &resume_dir, &opts_interrupt).unwrap_err();
        assert!(format!("{err:#}").contains("simulated interrupt"));

        let opts_resume = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Jpeg,
            jpeg_quality: 85,
            resume: true,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: None,
        };
        export_deep_zoom_from_image(&img, &resume_dir, &opts_resume).unwrap();

        fn collect_files(root: &Path, cur: &Path, out: &mut Vec<PathBuf>) {
            let rd = std::fs::read_dir(cur).unwrap();
            for e in rd.filter_map(Result::ok) {
                let p = e.path();
                if p.is_dir() {
                    collect_files(root, &p, out);
                } else if p.is_file() {
                    out.push(p.strip_prefix(root).unwrap().to_path_buf());
                }
            }
        }

        let mut full_files = Vec::new();
        collect_files(&full_dir, &full_dir, &mut full_files);
        full_files.sort();

        for rel in full_files {
            let a = std::fs::read(full_dir.join(&rel)).unwrap();
            let b = std::fs::read(resume_dir.join(&rel)).unwrap();
            assert_eq!(a, b, "mismatch at {}", rel.display());
        }
    }

    #[test]
    fn deepzoom_raw_resume_matches_uninterrupted_output() {
        let img = test_image().to_rgba8();
        let (w, h) = img.dimensions();
        let dir = tempfile::tempdir().unwrap();
        let raw_path = dir.path().join("in.rgba8.raw");
        std::fs::write(&raw_path, img.as_raw()).unwrap();

        let full_dir = dir.path().join("full_raw");
        let resume_dir = dir.path().join("resume_raw");

        let opts_full = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Jpeg,
            jpeg_quality: 85,
            resume: false,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: None,
        };
        export_deep_zoom_from_rgba8_raw(&raw_path, w, h, &full_dir, &opts_full).unwrap();

        let opts_interrupt = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Jpeg,
            jpeg_quality: 85,
            resume: true,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: Some(3),
        };
        let err = export_deep_zoom_from_rgba8_raw(&raw_path, w, h, &resume_dir, &opts_interrupt)
            .unwrap_err();
        assert!(format!("{err:#}").contains("simulated interrupt"));

        let opts_resume = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Jpeg,
            jpeg_quality: 85,
            resume: true,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: None,
        };
        export_deep_zoom_from_rgba8_raw(&raw_path, w, h, &resume_dir, &opts_resume).unwrap();

        fn collect_files(root: &Path, cur: &Path, out: &mut Vec<PathBuf>) {
            let rd = std::fs::read_dir(cur).unwrap();
            for e in rd.filter_map(Result::ok) {
                let p = e.path();
                if p.is_dir() {
                    collect_files(root, &p, out);
                } else if p.is_file() {
                    out.push(p.strip_prefix(root).unwrap().to_path_buf());
                }
            }
        }

        let mut full_files = Vec::new();
        collect_files(&full_dir, &full_dir, &mut full_files);
        full_files.sort();

        for rel in full_files {
            let a = std::fs::read(full_dir.join(&rel)).unwrap();
            let b = std::fs::read(resume_dir.join(&rel)).unwrap();
            assert_eq!(a, b, "mismatch at {}", rel.display());
        }
    }

    #[test]
    fn deepzoom_resume_regenerates_missing_tiles_even_if_checkpoint_says_complete() {
        let img = test_image();
        let dir = tempfile::tempdir().unwrap();
        let out_dir = dir.path().join("dz");

        let opts_interrupt = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Jpeg,
            jpeg_quality: 85,
            resume: true,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: Some(3),
        };
        let err = export_deep_zoom_from_image(&img, &out_dir, &opts_interrupt).unwrap_err();
        assert!(format!("{err:#}").contains("simulated interrupt"));

        // Delete one tile that was likely checkpointed as completed.
        let tiles_root = out_dir.join("tiles");
        let mut deleted_one = false;
        for level_dir in std::fs::read_dir(&tiles_root)
            .unwrap()
            .filter_map(Result::ok)
        {
            let p = level_dir.path();
            if !p.is_dir() {
                continue;
            }
            for f in std::fs::read_dir(&p).unwrap().filter_map(Result::ok) {
                let fp = f.path();
                if fp.is_file() {
                    let _ = std::fs::remove_file(&fp);
                    deleted_one = true;
                    break;
                }
            }
            if deleted_one {
                break;
            }
        }
        assert!(deleted_one, "expected to delete at least one tile");

        let opts_resume = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Jpeg,
            jpeg_quality: 85,
            resume: true,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: None,
        };
        export_deep_zoom_from_image(&img, &out_dir, &opts_resume).unwrap();

        // Ensure export is complete (manifest exists and tiles exist).
        let mf: DeepZoomManifestV1 =
            serde_json::from_slice(&std::fs::read(out_dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(mf.width, 16);
        assert_eq!(mf.height, 8);
        assert!(!mf.levels.is_empty());
        let sample = out_dir.join("tiles").join("0").join("0_0.jpg");
        assert!(sample.is_file());
    }

    #[test]
    fn deepzoom_resume_regenerates_truncated_tiles_even_if_checkpoint_says_complete() {
        let img = test_image();
        let dir = tempfile::tempdir().unwrap();
        let out_dir = dir.path().join("dz");

        let opts_interrupt = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Png,
            jpeg_quality: 90,
            resume: true,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: Some(3),
        };
        let err = export_deep_zoom_from_image(&img, &out_dir, &opts_interrupt).unwrap_err();
        assert!(format!("{err:#}").contains("simulated interrupt"));

        let tile_path = out_dir.join("tiles").join("4").join("0_0.png");
        assert!(tile_path.is_file());
        std::fs::write(&tile_path, b"not a png").unwrap();

        let opts_resume = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Png,
            jpeg_quality: 90,
            resume: true,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: None,
        };
        export_deep_zoom_from_image(&img, &out_dir, &opts_resume).unwrap();

        let repaired = image::open(&tile_path).unwrap();
        assert_eq!((repaired.width(), repaired.height()), (4, 4));
    }

    #[test]
    fn deepzoom_can_resume_from_existing_tiles_without_checkpoint_file() {
        let img = test_image();
        let dir = tempfile::tempdir().unwrap();
        let out_dir = dir.path().join("dz");

        let opts = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Png,
            jpeg_quality: 90,
            resume: true,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: None,
        };
        export_deep_zoom_from_image(&img, &out_dir, &opts).unwrap();

        // Simulate a previous successful run where the checkpoint was removed.
        let _ = std::fs::remove_file(out_dir.join("deepzoom_state.json"));

        // Re-run with resume: should treat existing tiles as completed and still succeed.
        export_deep_zoom_from_image(&img, &out_dir, &opts).unwrap();
        assert!(out_dir.join("manifest.json").is_file());
    }

    #[test]
    fn deepzoom_refuses_incompatible_resume_when_clean_on_mismatch_is_false() {
        let img = test_image();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("dz");

        // First export writes a manifest.
        let opts1 = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Png,
            jpeg_quality: 90,
            resume: false,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: None,
        };
        export_deep_zoom_from_image(&img, &out, &opts1).unwrap();

        // Second export tries to resume with incompatible params, and refuses when not cleaning.
        let opts2 = DeepZoomExportOptions {
            tile_size: 8,
            format: DeepZoomTileFormat::Png,
            jpeg_quality: 90,
            resume: true,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: false,
            #[cfg(test)]
            stop_after_tiles: None,
        };
        let err = export_deep_zoom_from_image(&img, &out, &opts2).unwrap_err();
        assert!(format!("{err:#}").contains("refusing to resume"));
    }

    #[test]
    fn deepzoom_raw_rejects_zero_dimensions() {
        let dir = tempfile::tempdir().unwrap();
        let raw_path = dir.path().join("in.rgba8.raw");
        std::fs::write(&raw_path, []).unwrap();
        let err = export_deep_zoom_from_rgba8_raw(
            &raw_path,
            0,
            1,
            &dir.path().join("out"),
            &DeepZoomExportOptions::default(),
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("dimensions must be non-zero"));
    }

    #[test]
    fn deepzoom_raw_hash_includes_middle_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.raw");
        let b = dir.path().join("b.raw");
        let mut bytes_a = vec![0u8; 3 * 1024 * 1024];
        let mut bytes_b = bytes_a.clone();
        bytes_a[1024 * 1024 + 7] = 1;
        bytes_b[1024 * 1024 + 7] = 2;
        std::fs::write(&a, &bytes_a).unwrap();
        std::fs::write(&b, &bytes_b).unwrap();

        let ha = rgba8_raw_hash_sha256(&a, bytes_a.len() as u64).unwrap();
        let hb = rgba8_raw_hash_sha256(&b, bytes_b.len() as u64).unwrap();
        assert_ne!(ha, hb);
    }

    #[test]
    fn deepzoom_raw_and_image_entry_points_produce_identical_tiles() {
        let img = test_image();
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();

        let dir = tempfile::tempdir().unwrap();
        let raw_path = dir.path().join("in.rgba8.raw");
        std::fs::write(&raw_path, rgba.as_raw()).unwrap();

        let opts = DeepZoomExportOptions {
            tile_size: 4,
            format: DeepZoomTileFormat::Png,
            jpeg_quality: 90,
            resume: false,
            checkpoint_every_tiles: 1,
            clean_on_mismatch: true,
            #[cfg(test)]
            stop_after_tiles: None,
        };
        let mf_raw =
            export_deep_zoom_from_rgba8_raw(&raw_path, w, h, &dir.path().join("raw_out"), &opts)
                .unwrap();
        let mf_img = export_deep_zoom_from_image(&img, &dir.path().join("img_out"), &opts).unwrap();
        assert_eq!(mf_raw, mf_img);

        for lvl in &mf_raw.levels {
            for ty in 0..lvl.tiles_y {
                for tx in 0..lvl.tiles_x {
                    let rel = tile_rel(lvl.level, tx, ty, opts.format);
                    let a = std::fs::read(dir.path().join("raw_out").join(&rel)).unwrap();
                    let b = std::fs::read(dir.path().join("img_out").join(&rel)).unwrap();
                    assert_eq!(a, b, "tile mismatch at {}", rel);
                }
            }
        }
    }
}
