pub const GAUSSIAN_5X5: [[f32; 5]; 5] = [
    [0.003765, 0.015019, 0.023792, 0.015019, 0.003765],
    [0.015019, 0.059912, 0.094907, 0.059912, 0.015019],
    [0.023792, 0.094907, 0.150342, 0.094907, 0.023792],
    [0.015019, 0.059912, 0.094907, 0.059912, 0.015019],
    [0.003765, 0.015019, 0.023792, 0.015019, 0.003765],
];

#[derive(Debug, Clone)]
pub struct RgbLevel {
    pub w: u32,
    pub h: u32,
    /// Interleaved RGB.
    pub data: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct ScalarLevel {
    pub w: u32,
    pub h: u32,
    pub data: Vec<f32>,
}

pub fn gaussian_downsample_rgb(level: &RgbLevel) -> RgbLevel {
    let (out_w, out_h, data) = gaussian_downsample_buffer::<3>(&level.data, level.w, level.h);
    RgbLevel {
        w: out_w,
        h: out_h,
        data,
    }
}

pub fn gaussian_downsample_scalar(level: &ScalarLevel) -> ScalarLevel {
    let (out_w, out_h, data) = gaussian_downsample_buffer::<1>(&level.data, level.w, level.h);
    ScalarLevel {
        w: out_w,
        h: out_h,
        data,
    }
}

/// 5x5 Gaussian + 2x decimation of a `w * h * C` interleaved buffer
/// (coarse pixel `ox` sits at fine `2 * ox`; edges clamp).
///
/// The kernel is symmetric, so the five fine rows fold into three lines and
/// each coarse sample takes 6 multiplies. Clamped row indices and lines
/// padded by two repeated pixels give the clamped edges without a separate
/// path. Single precision: within 2e-7 of the f64 sum, far below one code
/// value of any output depth (2026-12-25).
fn gaussian_downsample_buffer<const C: usize>(
    data: &[f32],
    w: u32,
    h: u32,
) -> (u32, u32, Vec<f32>) {
    let out_w = w.div_ceil(2);
    let out_h = h.div_ceil(2);
    let mut out = vec![0.0f32; (out_w as usize) * (out_h as usize) * C];
    if w == 0 || h == 0 {
        return (out_w, out_h, out);
    }
    let row_len = w as usize * C;
    let last = h as usize - 1;
    let [[wa, wb, wc, ..], [_, wd, we, ..], [_, _, wf, ..], ..] = GAUSSIAN_5X5;
    // Output rows are independent, so bands of rows run in parallel.
    let band = |out: &mut [f32], y0: usize, y1: usize| {
        let mut outer = vec![0.0f32; row_len + 4 * C];
        let mut inner = vec![0.0f32; row_len + 4 * C];
        let mut center = vec![0.0f32; row_len + 4 * C];
        for (oy, out) in (y0..y1).zip(out.chunks_exact_mut(out_w as usize * C)) {
            let row = |dy: usize| {
                let y = (2 * oy + dy).saturating_sub(2).min(last);
                &data[y * row_len..(y + 1) * row_len]
            };
            fold_rows::<C>(&mut outer, 2, row(0), Some(row(4)));
            fold_rows::<C>(&mut inner, 2, row(1), Some(row(3)));
            fold_rows::<C>(&mut center, 2, row(2), None);
            let (o, m, n) = (&outer[..], &inner[..], &center[..]);
            for (p, out) in out.as_chunks_mut::<C>().0.iter_mut().enumerate() {
                let at = 2 * p * C;
                let (o, m, n) = (&o[at..at + 5 * C], &m[at..at + 5 * C], &n[at..at + 5 * C]);
                for (c, out) in out.iter_mut().enumerate() {
                    *out = wa * (o[c] + o[4 * C + c])
                        + wb * (o[C + c] + o[3 * C + c] + m[c] + m[4 * C + c])
                        + wc * (o[2 * C + c] + n[c] + n[4 * C + c])
                        + wd * (m[C + c] + m[3 * C + c])
                        + we * (m[2 * C + c] + n[C + c] + n[3 * C + c])
                        + wf * n[2 * C + c];
                }
            }
        }
    };
    for_row_bands(&mut out, out_w as usize * C, out_h as usize, band);
    (out_w, out_h, out)
}

/// `line = a + b` with `pad` pixels before it and the rest of `line` after it
/// repeating the end pixels.
fn fold_rows<const C: usize>(line: &mut [f32], pad: usize, a: &[f32], b: Option<&[f32]>) {
    let end = pad * C + a.len();
    let middle = &mut line[pad * C..end];
    match b {
        Some(b) => {
            for ((line, a), b) in middle.iter_mut().zip(a).zip(b) {
                *line = a + b;
            }
        }
        None => middle.copy_from_slice(a),
    }
    let (first, last): ([f32; C], [f32; C]) = (
        std::array::from_fn(|c| line[pad * C + c]),
        std::array::from_fn(|c| line[end - C + c]),
    );
    line[..pad * C].as_chunks_mut::<C>().0.fill(first);
    line[end..].as_chunks_mut::<C>().0.fill(last);
}

/// Rows per parallel band, and the smallest buffer (in samples) worth
/// splitting: a pyramid level below it runs as one band.
pub(super) const BAND_ROWS: usize = 64;
pub(super) const PARALLEL_MIN_SAMPLES: usize = 1 << 18;

/// Run `body(rows, y0, y1)` over bands of whole rows of `out` (`row_len`
/// samples per row), in parallel for large buffers. Each call writes only
/// its own rows, so the result does not depend on the banding.
pub(super) fn for_row_bands<F>(out: &mut [f32], row_len: usize, rows: usize, body: F)
where
    F: Fn(&mut [f32], usize, usize) + Sync,
{
    use rayon::prelude::*;
    if row_len == 0 || rows == 0 {
        return;
    }
    if out.len() < PARALLEL_MIN_SAMPLES {
        body(out, 0, rows);
        return;
    }
    out.par_chunks_mut(BAND_ROWS * row_len)
        .enumerate()
        .for_each(|(band, chunk)| {
            let y0 = band * BAND_ROWS;
            body(chunk, y0, y0 + chunk.len() / row_len);
        });
}

/// Weights of [`RgbExpansion`] for one phase of the fine pixel, indexed
/// `[outer or inner coarse row][outer or inner coarse column]`: the 5x5
/// Gaussian applied to the bilinear expansion, written in coarse samples.
const fn expansion_weights(odd_y: bool, odd_x: bool) -> [[f32; 2]; 2] {
    // Share of the Gaussian's taps at distance 2, 1 and 0 that lands on an
    // outer and on an inner coarse sample. An even fine pixel lies on a coarse
    // one (outer, inner, outer), an odd one between two (outer, inner, inner,
    // outer).
    const EVEN: [[f64; 3]; 2] = [[1.0, 0.5, 0.0], [0.0, 1.0, 1.0]];
    const ODD: [[f64; 3]; 2] = [[0.5, 0.0, 0.0], [0.5, 1.0, 0.5]];
    let rows = if odd_y { ODD } else { EVEN };
    let columns = if odd_x { ODD } else { EVEN };
    let mut weights = [[0.0f32; 2]; 2];
    let mut at = 0;
    while at < 36 {
        let (r, c, i, j) = (at / 18, at / 9 % 2, at / 3 % 3, at % 3);
        weights[r][c] += (rows[r][i] * GAUSSIAN_5X5[i][j] as f64 * columns[c][j]) as f32;
        at += 1;
    }
    weights
}

/// Expansion of a pyramid level to its finer size, one row at a time.
///
/// The operator is a bilinear expansion on the grid of the decimation (coarse
/// pixel `x` sits at fine `2 * x`, so `fx = x / 2`) followed by the 5x5
/// Gaussian, with clamped edges. It is evaluated directly on the coarse
/// samples (2026-12-25): the fine level is never blurred, which leaves about a
/// quarter of the arithmetic. Clamping the coarse index is the same as
/// clamping both steps, because the fine size is `2 * n` or `2 * n - 1`.
pub(super) struct RgbExpansion<'a> {
    src: &'a RgbLevel,
    fine_w: usize,
}

/// Line buffers of [`RgbExpansion::row`].
#[derive(Default)]
pub(super) struct ExpansionScratch {
    outer: Vec<f32>,
    inner: Vec<f32>,
    even: Vec<f32>,
    odd: Vec<f32>,
}

impl<'a> RgbExpansion<'a> {
    pub(super) fn new(src: &'a RgbLevel, fine_w: u32, fine_h: u32) -> Self {
        assert_eq!(
            (src.w, src.h),
            (fine_w.div_ceil(2), fine_h.div_ceil(2)),
            "a level expands to the size it was decimated from"
        );
        Self {
            src,
            fine_w: fine_w as usize,
        }
    }

    /// Write the RGB samples `x0..x1` of fine row `y`; `x0` is even.
    pub(super) fn row(
        &self,
        y: usize,
        x0: usize,
        x1: usize,
        scratch: &mut ExpansionScratch,
        out: &mut [f32],
    ) {
        const C: usize = 3;
        debug_assert!(x0.is_multiple_of(2) && x0 < x1 && x1 <= self.fine_w);
        const WEIGHTS: [[[[f32; 2]; 2]; 2]; 2] = [
            [
                expansion_weights(false, false),
                expansion_weights(false, true),
            ],
            [
                expansion_weights(true, false),
                expansion_weights(true, true),
            ],
        ];
        // Coarse columns `m0..m1` carry the wanted samples; their filter reads
        // one column before and two after.
        let (m0, m1) = (x0 / 2, x1.div_ceil(2));
        let n = m1 - m0;
        let cw = self.src.w as usize;
        let (lo, hi) = (m0.saturating_sub(1), (m1 + 2).min(cw));
        let pad = usize::from(m0 == 0);
        let last = self.src.h as usize - 1;
        let row = |r: usize| {
            let start = r.min(last) * cw * C;
            &self.src.data[start + lo * C..start + hi * C]
        };
        for line in [&mut scratch.outer, &mut scratch.inner] {
            line.resize((n + 3) * C, 0.0);
        }
        for line in [&mut scratch.even, &mut scratch.odd] {
            line.resize(n * C, 0.0);
        }
        let k = y / 2;
        let odd = y % 2;
        fold_rows::<C>(
            &mut scratch.outer,
            pad,
            row(k.saturating_sub(1)),
            Some(row(k + 1 + odd)),
        );
        fold_rows::<C>(
            &mut scratch.inner,
            pad,
            row(k),
            (odd == 1).then(|| row(k + 1)),
        );
        let (o, i) = (&scratch.outer[..(n + 3) * C], &scratch.inner[..(n + 3) * C]);
        let [[eoo, eoi], [eio, eii]] = WEIGHTS[odd][0];
        let [[doo, doi], [dio, dii]] = WEIGHTS[odd][1];
        let len = n * C;
        let (o0, o1, o2, o3) = (
            &o[..len],
            &o[C..][..len],
            &o[2 * C..][..len],
            &o[3 * C..][..len],
        );
        let (i0, i1, i2, i3) = (
            &i[..len],
            &i[C..][..len],
            &i[2 * C..][..len],
            &i[3 * C..][..len],
        );
        let (even, odd) = (&mut scratch.even[..len], &mut scratch.odd[..len]);
        for j in 0..len {
            even[j] = eoo * (o0[j] + o2[j]) + eoi * o1[j] + eio * (i0[j] + i2[j]) + eii * i1[j];
            odd[j] = doo * (o0[j] + o3[j])
                + doi * (o1[j] + o2[j])
                + dio * (i0[j] + i3[j])
                + dii * (i1[j] + i2[j]);
        }
        let out = &mut out[..(x1 - x0) * C];
        let (pairs, single) = out.as_chunks_mut::<{ 2 * C }>();
        for ((out, even), odd) in pairs
            .iter_mut()
            .zip(even.as_chunks::<C>().0)
            .zip(odd.as_chunks::<C>().0)
        {
            out[..C].copy_from_slice(even);
            out[C..].copy_from_slice(odd);
        }
        if !single.is_empty() {
            single.copy_from_slice(&even[len - C..]);
        }
    }
}

/// The whole expansion as a level (see [`RgbExpansion`]).
pub fn pyr_up_rgb(src: &RgbLevel, dst_w: u32, dst_h: u32) -> RgbLevel {
    let row_len = dst_w as usize * 3;
    let mut data = vec![0.0f32; row_len * dst_h as usize];
    if !data.is_empty() {
        let up = RgbExpansion::new(src, dst_w, dst_h);
        for_row_bands(&mut data, row_len, dst_h as usize, |out, y0, y1| {
            let mut scratch = ExpansionScratch::default();
            for (y, out) in (y0..y1).zip(out.chunks_exact_mut(row_len)) {
                up.row(y, 0, dst_w as usize, &mut scratch, out);
            }
        });
    }
    RgbLevel {
        w: dst_w,
        h: dst_h,
        data,
    }
}

pub fn build_gaussian_pyramid_rgb(base: RgbLevel, levels: u32) -> Vec<RgbLevel> {
    // Each level is MOVED into place (2026-12-05 render-speed work): the
    // previous walk pushed a full-buffer clone of every level, one avoided
    // memcpy per level per pyramid. The downsample sequence is unchanged,
    // so the produced values are identical.
    let mut out = Vec::new();
    let mut cur = base;
    for _ in 1..levels.max(1) {
        let next = gaussian_downsample_rgb(&cur);
        out.push(std::mem::replace(&mut cur, next));
        if cur.w <= 1 && cur.h <= 1 {
            break;
        }
    }
    out.push(cur);
    out
}

/// The levels above a borrowed `w * h` RGB base: what
/// [`build_gaussian_pyramid_rgb`] returns after its first level.
pub(super) fn gaussian_downsample_rgb_base(
    base: &[f32],
    w: u32,
    h: u32,
    levels: u32,
) -> Vec<RgbLevel> {
    let mut out: Vec<RgbLevel> = Vec::new();
    for _ in 1..levels.max(1) {
        let (fine, fw, fh) = out.last().map_or((base, w, h), |l| (&l.data[..], l.w, l.h));
        if fw <= 1 && fh <= 1 {
            break;
        }
        let (w, h, data) = gaussian_downsample_buffer::<3>(fine, fw, fh);
        out.push(RgbLevel { w, h, data });
    }
    out
}

pub fn build_gaussian_pyramid_scalar(base: ScalarLevel, levels: u32) -> Vec<ScalarLevel> {
    // Move-based build: see build_gaussian_pyramid_rgb.
    let mut out = Vec::new();
    let mut cur = base;
    for _ in 1..levels.max(1) {
        let next = gaussian_downsample_scalar(&cur);
        out.push(std::mem::replace(&mut cur, next));
        if cur.w <= 1 && cur.h <= 1 {
            break;
        }
    }
    out.push(cur);
    out
}

pub fn build_laplacian_pyramid_rgb(gauss: Vec<RgbLevel>) -> Vec<RgbLevel> {
    if gauss.is_empty() {
        return Vec::new();
    }
    let mut lap = Vec::new();
    let mut levels = gauss.into_iter();
    let mut cur = levels.next().expect("checked non-empty above");
    loop {
        let next = match levels.next() {
            Some(n) => n,
            None => {
                // Coarsest level: the laplacian keeps it verbatim (moved,
                // not cloned).
                lap.push(cur);
                break;
            }
        };
        let up = pyr_up_rgb(&next, cur.w, cur.h);
        let mut data = cur.data;
        for (d, u) in data.iter_mut().zip(&up.data) {
            *d -= *u;
        }
        lap.push(RgbLevel {
            w: cur.w,
            h: cur.h,
            data,
        });
        cur = next;
    }
    lap
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clamp_i(v: i32, lo: i32, hi: i32) -> i32 {
        v.max(lo).min(hi)
    }

    /// Single precision against the f64 oracle, on samples up to 1.5.
    fn close(got: &[f32], want: &[f32]) -> bool {
        got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() <= 1.0e-6)
    }

    /// The per-pixel definitions (bilinear expansion, then the 5x5 Gaussian,
    /// in f64), kept as the oracle of the fast kernels.
    fn reference_pyr_up<const C: usize>(
        src: &[f32],
        sw: u32,
        sh: u32,
        dw: u32,
        dh: u32,
    ) -> Vec<f32> {
        let mut up = vec![0.0f32; (dw as usize) * (dh as usize) * C];
        for y in 0..dh as usize {
            for x in 0..dw as usize {
                let fx = (x as f32) * 0.5;
                let fy = (y as f32) * 0.5;
                let x0 = fx.floor() as i32;
                let y0 = fy.floor() as i32;
                let x1 = (x0 + 1).min((sw as i32) - 1);
                let y1 = (y0 + 1).min((sh as i32) - 1);
                let tx = fx - (x0 as f32);
                let ty = fy - (y0 as f32);
                let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
                let p = |xx: i32, yy: i32, c: usize| -> f32 {
                    let xx = xx.max(0) as u32;
                    let yy = yy.max(0) as u32;
                    src[((yy as usize) * (sw as usize) + (xx as usize)) * C + c]
                };
                let di = (y * (dw as usize) + x) * C;
                for c in 0..C {
                    let a0 = lerp(p(x0, y0, c), p(x1, y0, c), tx);
                    let a1 = lerp(p(x0, y1, c), p(x1, y1, c), tx);
                    up[di + c] = lerp(a0, a1, ty);
                }
            }
        }
        let (w_i, h_i, w_us) = (dw as i32, dh as i32, dw as usize);
        let mut out = vec![0.0f32; up.len()];
        for y in 0..dh as usize {
            for x in 0..w_us {
                let mut acc = [0.0f64; C];
                for ky in 0..5i32 {
                    for kx in 0..5i32 {
                        let sx = clamp_i(x as i32 + (kx - 2), 0, w_i - 1) as usize;
                        let sy = clamp_i(y as i32 + (ky - 2), 0, h_i - 1) as usize;
                        let wgt = GAUSSIAN_5X5[ky as usize][kx as usize] as f64;
                        for c in 0..C {
                            acc[c] += (up[(sy * w_us + sx) * C + c] as f64) * wgt;
                        }
                    }
                }
                for c in 0..C {
                    out[(y * w_us + x) * C + c] = acc[c] as f32;
                }
            }
        }
        out
    }

    fn reference_downsample<const C: usize>(src: &[f32], w: u32, h: u32) -> Vec<f32> {
        let (ow, oh) = (w.div_ceil(2), h.div_ceil(2));
        let mut out = vec![0.0f32; (ow * oh) as usize * C];
        for oy in 0..oh as i32 {
            for ox in 0..ow as i32 {
                let mut acc = [0.0f64; C];
                for ky in 0..5i32 {
                    for kx in 0..5i32 {
                        let sx = clamp_i(ox * 2 + kx - 2, 0, w as i32 - 1) as usize;
                        let sy = clamp_i(oy * 2 + ky - 2, 0, h as i32 - 1) as usize;
                        let wgt = GAUSSIAN_5X5[ky as usize][kx as usize] as f64;
                        for c in 0..C {
                            acc[c] += (src[(sy * w as usize + sx) * C + c] as f64) * wgt;
                        }
                    }
                }
                for c in 0..C {
                    out[(oy as usize * ow as usize + ox as usize) * C + c] = acc[c] as f32;
                }
            }
        }
        out
    }

    #[test]
    fn downsample_matches_the_per_pixel_reference() {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ((state >> 11) as f64 / (1u64 << 53) as f64) as f32 * 2.0 - 0.5
        };
        for &(w, h) in &[
            (1u32, 1u32),
            (2, 2),
            (3, 3),
            (4, 5),
            (5, 4),
            (6, 9),
            (33, 17),
            (64, 41),
            (129, 70),
        ] {
            let rgb: Vec<f32> = (0..w * h * 3).map(|_| next()).collect();
            let got = gaussian_downsample_rgb(&RgbLevel {
                w,
                h,
                data: rgb.clone(),
            })
            .data;
            let want = reference_downsample::<3>(&rgb, w, h);
            assert!(close(&got, &want), "rgb {w}x{h}");
            let gray: Vec<f32> = (0..w * h).map(|_| next()).collect();
            let got = gaussian_downsample_scalar(&ScalarLevel {
                w,
                h,
                data: gray.clone(),
            })
            .data;
            let want = reference_downsample::<1>(&gray, w, h);
            assert!(close(&got, &want), "scalar {w}x{h}");
        }
    }

    #[test]
    fn expansion_matches_the_per_pixel_reference() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ((state >> 11) as f64 / (1u64 << 53) as f64) as f32 * 2.0 - 0.5
        };
        for &(dw, dh) in &[
            (1u32, 1u32),
            (2, 3),
            (4, 4),
            (5, 5),
            (7, 6),
            (33, 17),
            (64, 41),
            (129, 70),
        ] {
            let (sw, sh) = (dw.div_ceil(2), dh.div_ceil(2));
            let rgb: Vec<f32> = (0..sw * sh * 3).map(|_| next()).collect();
            let got = pyr_up_rgb(
                &RgbLevel {
                    w: sw,
                    h: sh,
                    data: rgb.clone(),
                },
                dw,
                dh,
            )
            .data;
            let want = reference_pyr_up::<3>(&rgb, sw, sh, dw, dh);
            assert!(close(&got, &want), "rgb {dw}x{dh}");
            // Any even start gives the same samples as the full row.
            let level = RgbLevel {
                w: sw,
                h: sh,
                data: rgb,
            };
            let up = RgbExpansion::new(&level, dw, dh);
            let mut scratch = ExpansionScratch::default();
            for y in 0..dh as usize {
                for x0 in (0..dw as usize).step_by(2) {
                    for x1 in x0 + 1..=dw as usize {
                        let mut part = vec![f32::NAN; (x1 - x0) * 3];
                        up.row(y, x0, x1, &mut scratch, &mut part);
                        let at = (y * dw as usize + x0) * 3;
                        assert_eq!(part, got[at..at + part.len()], "{dw}x{dh} {y} {x0}..{x1}");
                    }
                }
            }
        }
    }

    #[test]
    fn pyramid_down_and_up_preserves_constant_image() {
        let w = 32;
        let h = 16;
        let mut base = vec![0.0f32; w * h * 3];
        for p in 0..(w * h) {
            base[p * 3] = 0.2;
            base[p * 3 + 1] = 0.4;
            base[p * 3 + 2] = 0.6;
        }
        let g0 = RgbLevel {
            w: w as u32,
            h: h as u32,
            data: base,
        };
        let g1 = gaussian_downsample_rgb(&g0);
        let up = pyr_up_rgb(&g1, g0.w, g0.h);
        let mut max_err = 0.0f32;
        for i in 0..g0.data.len() {
            max_err = max_err.max((g0.data[i] - up.data[i]).abs());
        }
        assert!(max_err < 1e-3, "max_err={max_err}");
    }

    /// Stride-2 grid inverse (CODE_REVIEW 2026-10-31 [Low] pyr_up lead): the
    /// decimation places coarse pixel `ox` at fine coordinate `2*ox`, so the
    /// expansion's bilinear stage must map destination `x` to coarse
    /// coordinate `x/2` — for both even (`dw = 2*sw`) and odd
    /// (`dw = 2*sw - 1`) target sizes, and independent of the target size.
    /// The previous align-corners mapping (`fx = x*(sw-1)/(dw-1)`) missed
    /// the decimation grid by up to half a coarse texel at the far edge when
    /// `dw != 2*sw - 1`. Pinned against the documented
    /// two-stage operator (bilinear at x/2, then the 5x5 Gaussian) computed
    /// in the test, to single precision.
    #[test]
    fn pyr_up_is_the_stride2_grid_inverse_of_the_decimation() {
        for (sw, dw) in [(8u32, 16u32), (8u32, 15u32), (7u32, 14u32), (7u32, 13u32)] {
            let mut src = vec![0.0f32; (sw * sw) as usize * 3];
            // Distinct per-texel values so the mapping is observable.
            for p in 0..(sw * sw) as usize {
                src[p * 3] = 0.1 + 0.8 * (p as f32 / (sw * sw) as f32);
                src[p * 3 + 1] = src[p * 3] * 0.5;
                src[p * 3 + 2] = 1.0 - src[p * 3];
            }
            let level = RgbLevel {
                w: sw,
                h: sw,
                data: src,
            };
            // Stage 1 reference: bilinear at fx = x/2 (clamped), f32 lerp —
            // the documented stride-2-consistent mapping.
            let swi = sw as i32;
            let mut stage1 = vec![0.0f32; (dw * dw) as usize * 3];
            for y in 0..dw {
                for x in 0..dw {
                    let (fx, fy) = ((x as f32) * 0.5, (y as f32) * 0.5);
                    let x0 = fx.floor() as i32;
                    let y0 = fy.floor() as i32;
                    let x1 = (x0 + 1).min(swi - 1);
                    let y1 = (y0 + 1).min(swi - 1);
                    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
                    let p = |xx: i32, yy: i32, c: usize| {
                        level.data
                            [((yy.max(0) as u32 * sw + xx.max(0) as u32) * 3 + c as u32) as usize]
                    };
                    let lerp = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
                    let di = ((y * dw + x) * 3) as usize;
                    for c in 0..3 {
                        let a0 = lerp(p(x0, y0, c), p(x1, y0, c), tx);
                        let a1 = lerp(p(x0, y1, c), p(x1, y1, c), tx);
                        stage1[di + c] = lerp(a0, a1, ty);
                    }
                }
            }
            // Stage 2 reference: GAUSSIAN_5X5 blur with edge clamping.
            let mut expected = vec![0.0f32; stage1.len()];
            for y in 0..dw {
                for x in 0..dw {
                    for c in 0..3 {
                        let mut acc = 0.0f64;
                        for ky in 0..5i32 {
                            for kx in 0..5i32 {
                                let sx = (x as i32 + kx - 2).clamp(0, dw as i32 - 1) as u32;
                                let sy = (y as i32 + ky - 2).clamp(0, dw as i32 - 1) as u32;
                                acc += stage1[((sy * dw + sx) * 3 + c) as usize] as f64
                                    * GAUSSIAN_5X5[ky as usize][kx as usize] as f64;
                            }
                        }
                        expected[((y * dw + x) * 3 + c) as usize] = acc as f32;
                    }
                }
            }
            let up = pyr_up_rgb(&level, dw, dw);
            assert!(
                close(&up.data, &expected),
                "pyr_up_rgb must be blur5(bilinear(x/2)) for sw={sw}, dw={dw}"
            );
        }
    }
}
