//! Brings the brightness and color of the frames together along the seams.
//!
//! One gain per frame and one falloff curve per lens cannot line up the skies
//! of developed photos, whose tone curves differ from frame to frame, or a sky
//! that changed between the shots. What is left is a step of a few levels, and
//! the blend hides it only over its own width, which shows in a clear sky.
//!
//! This module solves for one smooth gain field per frame on a coarse grid of
//! canvas cells. At the seams the fields of the two frames take up the
//! difference between them; away from the seams they fade out over about
//! [`SPREAD`] units, far too slowly to be seen. Smooth places decide; textured
//! ones hide a step and only keep the field from adding one.
//!
//! Clipped white stays white, and places where the frames show different things
//! have no say.
//!
//! Like the bends of [`super::seam_align`], the fields depend on the canvas,
//! the labels and the frames only, never on the tiles.

use rayon::prelude::*;

use super::seam_align::Frames;
use crate::seam::SeamMap;

/// Side of a cell, in units (1/4000 of a frame's long side on the canvas).
const CELL: f64 = 32.0;
/// Distance over which a correction fades out.
const SPREAD: f64 = 800.0;
/// Cells on each side of a seam where the frames are compared.
const BAND: usize = 2;
/// How firmly a cell holds the difference it measures, against the smoothness
/// of the fields, in smooth and in textured places.
const HOLD: f32 = 0.3;
const HOLD_TEXTURE: f32 = 0.02;
/// Relative brightness changes inside a cell that count as texture. This and
/// [`DIFFERENT`] hold for a bright sky and widen for dark places ([`leeway`]).
const TEXTURE: f32 = 0.025;
/// Log differences above the first value lose weight, above the second have
/// none: the frames show different things.
const DIFFERENT: [f32; 2] = [0.25, 0.4];
/// Samples per side of a cell.
const SAMPLES: i32 = 6;
/// Linear values that are too dark to compare.
const DARK: f32 = 0.002;
/// Corrections fade out between these linear values (of the darkest channel).
const WHITE: [f32; 2] = [0.85, 0.97];
/// Not an unknown.
const NONE: u32 = u32::MAX;

type Rgb = [f32; 3];

/// Cells of the canvas.
#[derive(Clone, Copy)]
struct Grid {
    cols: usize,
    rows: usize,
    /// Side of a cell in pixels.
    cell: f64,
    /// The left edge goes on where the right one ends.
    wraps: bool,
}

/// Difference between two unknowns that a cell asks for, per channel.
struct Tie {
    a: u32,
    b: u32,
    weight: Rgb,
    step: Rgb,
}

/// Gain fields of all frames.
pub(crate) struct SeamLevel {
    grid: Grid,
    /// Per frame, gain minus one at the cell centers; `None` = no change.
    fields: Vec<Option<Vec<Rgb>>>,
}

/// What a frame shows in one cell.
#[derive(Clone, Copy)]
struct Look {
    /// Of the mean; `None` = too dark to tell.
    log: [Option<f32>; 3],
    /// 0 for texture, 1 for a smooth surface.
    smooth: f32,
    leeway: f32,
}

impl SeamLevel {
    /// Fields for `n` frames that the blend reads up to `reach` pixels past
    /// their labels. `None` where nothing has to change.
    pub(crate) fn estimate(
        seam: &SeamMap,
        n: usize,
        reach: u32,
        wraps: bool,
        frames: &dyn Frames,
    ) -> Option<Self> {
        let SeamMap::LabelMap {
            width,
            height,
            labels,
        } = seam;
        let (w, h) = (*width as usize, *height as usize);
        // The grid ends on the canvas edge, so that both edges can meet.
        let cols = (w as f64 / (CELL * unit_px(labels, w, h, n, frames)?)).round() as usize;
        let cols = cols.max(1);
        let cell = w as f64 / cols as f64;
        let grid = Grid {
            cols,
            rows: (h as f64 / cell).ceil() as usize,
            cell,
            wraps,
        };
        let owners = grid.owners(labels, w, h, n);
        // Where each frame is compared with others, and where the blend reads it.
        let (band, region): (Vec<_>, Vec<_>) = (0..n)
            .into_par_iter()
            .map(|i| {
                let owned: Vec<bool> = owners.iter().map(|o| o.contains(&(i as u16))).collect();
                let reach = (f64::from(reach) / cell).ceil() as usize + BAND + 1;
                (grid.dilate(&owned, BAND), grid.dilate(&owned, reach))
            })
            .unzip();
        let mut count = 0u32;
        let index: Vec<Vec<u32>> = region
            .iter()
            .map(|region| {
                let number = |&inside: &bool| {
                    count += u32::from(inside);
                    if inside {
                        count - 1
                    } else {
                        NONE
                    }
                };
                region.iter().map(number).collect()
            })
            .collect();
        let ties = ties(&grid, &band, &index, frames);
        if ties.is_empty() {
            return None;
        }
        let links = grid.links(&index);
        let solved: Vec<Vec<f32>> = (0..3usize)
            .into_par_iter()
            .map(|c| solve(count as usize, &links, &ties, c))
            .collect();
        let fields: Vec<Option<Vec<Rgb>>> = index
            .iter()
            .map(|index| {
                let gain = |&k: &u32| match k {
                    NONE => [0.0; 3],
                    k => std::array::from_fn(|c| solved[c][k as usize].exp_m1()),
                };
                let field: Vec<Rgb> = index.iter().map(gain).collect();
                // Less than a tenth of an 8-bit level.
                let seen = field.iter().flatten().any(|v| v.abs() > 5e-4);
                seen.then_some(field)
            })
            .collect();
        fields
            .iter()
            .any(Option::is_some)
            .then_some(Self { grid, fields })
    }

    /// Applies the field of frame `i` to a tile of it, `w` pixels wide, at
    /// `(x0, y0)` of the canvas.
    pub(crate) fn apply(&self, i: usize, (x0, y0, w): (u32, u32, u32), rgb: &mut [f32]) {
        let Some(field) = &self.fields[i] else {
            return;
        };
        let Grid {
            cols,
            rows,
            cell,
            wraps,
        } = self.grid;
        // The cells on both sides of a pixel, and the way from one to the other.
        let locate = |p: f64, cells: usize, wraps: bool| {
            let t = (p + 0.5) / cell - 0.5;
            let k = t.floor();
            let at = |k: f64| {
                if wraps {
                    k.rem_euclid(cells as f64) as usize
                } else {
                    k.clamp(0.0, cells as f64 - 1.0) as usize
                }
            };
            (at(k), at(k + 1.0), (t - k) as f32)
        };
        let columns: Vec<_> = (x0..x0 + w)
            .map(|x| locate(f64::from(x), cols, wraps))
            .collect();
        // Runs of pixels between the same two cells.
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for (x, column) in columns.iter().enumerate() {
            if x == 0 || columns[x - 1].0 != column.0 || columns[x - 1].1 != column.1 {
                runs.push((x, x));
            }
            if let Some(run) = runs.last_mut() {
                run.1 = x + 1;
            }
        }
        for (y, row) in rgb.chunks_exact_mut(w as usize * 3).enumerate() {
            let (above, below, v) = locate(f64::from(y0) + y as f64, rows, false);
            let (above, below) = (&field[above * cols..], &field[below * cols..]);
            let row = row.as_chunks_mut::<3>().0;
            for &(from, to) in &runs {
                let (left, right, _) = columns[from];
                let down = |k: usize| -> Rgb {
                    std::array::from_fn(|c| above[k][c] + (below[k][c] - above[k][c]) * v)
                };
                let (left, right) = (down(left), down(right));
                if left == [0.0; 3] && right == [0.0; 3] {
                    continue;
                }
                let along: Rgb = std::array::from_fn(|c| right[c] - left[c]);
                for (rgb, &(_, _, u)) in row[from..to].iter_mut().zip(&columns[from..to]) {
                    // White stays white.
                    let least = rgb[0].min(rgb[1]).min(rgb[2]);
                    let part = ((WHITE[1] - least) * (1.0 / (WHITE[1] - WHITE[0]))).clamp(0.0, 1.0);
                    for c in 0..3 {
                        rgb[c] *= 1.0 + (left[c] + along[c] * u) * part;
                    }
                }
            }
        }
    }
}

impl Grid {
    /// The frames that own a part of each cell.
    fn owners(&self, labels: &[u16], w: usize, h: usize, n: usize) -> Vec<Vec<u16>> {
        let range = |c: usize, end: usize| {
            let from = (c as f64 * self.cell) as usize;
            from..(((c + 1) as f64 * self.cell).ceil() as usize).min(end)
        };
        (0..self.rows * self.cols)
            .into_par_iter()
            .map(|k| {
                let mut found: Vec<u16> = Vec::new();
                for y in range(k / self.cols, h) {
                    for &l in &labels[y * w..][range(k % self.cols, w)] {
                        if usize::from(l) < n && found.last() != Some(&l) && !found.contains(&l) {
                            found.push(l);
                        }
                    }
                }
                found
            })
            .collect()
    }

    /// The cells within `r` cells of the marked ones.
    fn dilate(&self, marked: &[bool], r: usize) -> Vec<bool> {
        let Grid { cols, rows, .. } = *self;
        let mut across = vec![false; marked.len()];
        for k in (0..marked.len()).filter(|&k| marked[k]) {
            let (x, row) = ((k % cols) as isize, k - k % cols);
            for u in x - r as isize..=x + r as isize {
                if self.wraps {
                    across[row + u.rem_euclid(cols as isize) as usize] = true;
                } else if (0..cols as isize).contains(&u) {
                    across[row + u as usize] = true;
                }
            }
        }
        let mut out = vec![false; marked.len()];
        for y in 0..rows {
            for v in y.saturating_sub(r)..(y + r + 1).min(rows) {
                for x in 0..cols {
                    out[v * cols + x] |= across[y * cols + x];
                }
            }
        }
        out
    }

    /// Unknowns of one frame in neighbouring cells.
    fn links(&self, index: &[Vec<u32>]) -> Vec<(u32, u32)> {
        let Grid { cols, rows, .. } = *self;
        let mut links = Vec::new();
        for index in index {
            for (k, &here) in index.iter().enumerate().filter(|(_, &here)| here != NONE) {
                let right = if k % cols + 1 < cols {
                    index[k + 1]
                } else if self.wraps && cols > 2 {
                    index[k + 1 - cols]
                } else {
                    NONE
                };
                let below = if k / cols + 1 < rows {
                    index[k + cols]
                } else {
                    NONE
                };
                links.extend(
                    [right, below]
                        .into_iter()
                        .filter(|&other| other != NONE)
                        .map(|other| (here, other)),
                );
            }
        }
        links
    }
}

/// What the frames ask for where two of them meet.
fn ties(grid: &Grid, band: &[Vec<bool>], index: &[Vec<u32>], frames: &dyn Frames) -> Vec<Tie> {
    let Grid {
        cols, rows, cell, ..
    } = *grid;
    let cells = cols * rows;
    let meets: Vec<bool> = (0..cells)
        .map(|k| band.iter().filter(|band| band[k]).count() > 1)
        .collect();
    let looks: Vec<Vec<Option<Look>>> = band
        .iter()
        .enumerate()
        .map(|(i, band)| {
            (0..cells)
                .into_par_iter()
                .map(|k| {
                    (meets[k] && band[k])
                        .then(|| look(frames, i, k % cols, k / cols, cell))
                        .flatten()
                })
                .collect()
        })
        .collect();
    // A cell next to texture is not smooth: the seam can lie there.
    let smooth = |i: usize, k: usize| {
        let (x, y) = (k % cols, k / cols);
        (y.saturating_sub(1)..(y + 2).min(rows))
            .flat_map(|v| (x.saturating_sub(1)..(x + 2).min(cols)).map(move |u| v * cols + u))
            .filter_map(|k| looks[i][k].as_ref())
            .fold(1.0f32, |least, look| least.min(look.smooth))
    };
    let mut ties = Vec::new();
    for k in (0..cells).filter(|&k| meets[k]) {
        let here: Vec<(usize, &Look)> = looks
            .iter()
            .enumerate()
            .filter_map(|(i, looks)| Some((i, looks[k].as_ref()?)))
            .collect();
        for (at, &(i, a)) in here.iter().enumerate() {
            for &(j, b) in &here[at + 1..] {
                let step: [Option<f32>; 3] = std::array::from_fn(|c| Some(b.log[c]? - a.log[c]?));
                let worst = step.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
                let worst = worst / a.leeway.min(b.leeway);
                let same = (DIFFERENT[1] - worst) / (DIFFERENT[1] - DIFFERENT[0]);
                let hold = HOLD_TEXTURE + (HOLD - HOLD_TEXTURE) * smooth(i, k).min(smooth(j, k));
                let hold = hold * same.clamp(0.0, 1.0);
                if hold > 0.0 && step.iter().any(Option::is_some) {
                    ties.push(Tie {
                        a: index[i][k],
                        b: index[j][k],
                        weight: step.map(|v| if v.is_some() { hold } else { 0.0 }),
                        step: step.map(|v| v.unwrap_or(0.0)),
                    });
                }
            }
        }
    }
    ties
}

/// Canvas pixels per unit.
fn unit_px(labels: &[u16], w: usize, h: usize, n: usize, frames: &dyn Frames) -> Option<f64> {
    let step = (w.max(h) / 64).max(1);
    let mut extents: Vec<f64> = (step / 2..h)
        .step_by(step)
        .flat_map(|y| (step / 2..w).step_by(step).map(move |x| (x, y)))
        .filter_map(|(x, y)| {
            let i = usize::from(labels[y * w + x]);
            (i < n).then(|| frames.extent(i, x as f64, y as f64))?
        })
        .collect();
    let mid = extents.len() / 2;
    (!extents.is_empty()).then(|| {
        let extent = *extents.select_nth_unstable_by(mid, f64::total_cmp).1;
        (extent / super::seam_align::UNITS_PER_FRAME).clamp(1.0 / 16.0, 4.0)
    })
}

/// How much more a relative difference may be in a place of linear brightness
/// `mean` than in a bright sky to look the same.
fn leeway(mean: f32) -> f32 {
    (0.2 / mean).powf(1.0 / 2.2).clamp(1.0, 2.5)
}

fn look(frames: &dyn Frames, i: usize, x: usize, y: usize, cell: f64) -> Option<Look> {
    let pitch = cell / f64::from(SAMPLES);
    let at = |k: usize| (k as f64) * cell + 0.5 * pitch;
    let samples = frames.samples(i, at(x), at(y), pitch, SAMPLES);
    let mut sum = [0.0f32; 3];
    // Means of 2 x 2 samples, against noise.
    const BLOCKS: usize = (SAMPLES / 2) as usize;
    let mut blocks = [0.0f32; BLOCKS * BLOCKS];
    let mut whitest = 0.0f32;
    for (k, sample) in samples.iter().enumerate() {
        let c = (*sample)?;
        let (u, v) = (k % SAMPLES as usize, k / SAMPLES as usize);
        blocks[v / 2 * BLOCKS + u / 2] += (c[0] + c[1] + c[2]) / 12.0;
        whitest = whitest.max(c[0].min(c[1]).min(c[2]));
        (0..3).for_each(|k| sum[k] += c[k]);
    }
    let count = samples.len() as f32;
    let mean = blocks.iter().sum::<f32>() / blocks.len() as f32;
    if mean <= DARK || whitest > WHITE[0] {
        return None;
    }
    let spread = blocks.iter().map(|b| (b - mean) * (b - mean)).sum::<f32>() / blocks.len() as f32;
    let leeway = leeway(mean);
    let texture = spread.sqrt() / mean / (TEXTURE * leeway);
    Some(Look {
        leeway,
        log: sum.map(|v| (v / count > DARK).then(|| (v / count).ln())),
        smooth: 1.0 / (1.0 + texture.powi(4)),
    })
}

/// Conjugate gradients on the normal equations of one channel.
fn solve(count: usize, links: &[(u32, u32)], ties: &[Tie], c: usize) -> Vec<f32> {
    let fade = (CELL / SPREAD).powi(2) as f32;
    let mut diagonal = vec![fade; count];
    let mut r = vec![0.0f32; count];
    for &(a, b) in links {
        diagonal[a as usize] += 1.0;
        diagonal[b as usize] += 1.0;
    }
    for Tie { a, b, weight, step } in ties {
        diagonal[*a as usize] += weight[c];
        diagonal[*b as usize] += weight[c];
        r[*a as usize] += weight[c] * step[c];
        r[*b as usize] -= weight[c] * step[c];
    }
    let times = |x: &[f32], out: &mut [f32]| {
        for ((out, x), d) in out.iter_mut().zip(x).zip(&diagonal) {
            *out = x * d;
        }
        for &(a, b) in links {
            out[a as usize] -= x[b as usize];
            out[b as usize] -= x[a as usize];
        }
        for Tie { a, b, weight, .. } in ties {
            out[*a as usize] -= weight[c] * x[*b as usize];
            out[*b as usize] -= weight[c] * x[*a as usize];
        }
    };
    let dot = |a: &[f32], b: &[f32]| -> f64 {
        a.iter()
            .zip(b)
            .map(|(a, b)| f64::from(*a) * f64::from(*b))
            .sum()
    };
    let mut x = vec![0.0f32; count];
    let mut z: Vec<f32> = r.iter().zip(&diagonal).map(|(r, d)| r / d).collect();
    let mut p = z.clone();
    let mut q = vec![0.0f32; count];
    let mut rz = dot(&r, &z);
    let goal = rz * 1e-6;
    for _ in 0..500 {
        if rz <= goal {
            break;
        }
        times(&p, &mut q);
        let alpha = (rz / dot(&p, &q)) as f32;
        for k in 0..count {
            x[k] += alpha * p[k];
            r[k] -= alpha * q[k];
            z[k] = r[k] / diagonal[k];
        }
        let next = dot(&r, &z);
        let beta = (next / rz) as f32;
        rz = next;
        for k in 0..count {
            p[k] = z[k] + beta * p[k];
        }
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 1200;
    const H: u32 = 800;

    /// Frames given by a function of `(frame, x, y)`.
    struct Scene<F>(F);

    impl<F: Fn(usize, f64, f64) -> Rgb + Sync> Frames for Scene<F> {
        fn sample(&self, i: usize, x: f64, y: f64) -> Option<Rgb> {
            let inside = (0.0..f64::from(W)).contains(&x) && (0.0..f64::from(H)).contains(&y);
            inside.then(|| (self.0)(i, x, y))
        }

        fn extent(&self, _: usize, _: f64, _: f64) -> Option<f64> {
            Some(f64::from(W))
        }
    }

    /// Frame 1 begins at `x = 600`.
    fn halves() -> SeamMap {
        SeamMap::LabelMap {
            width: W,
            height: H,
            labels: (0..W * H).map(|p| u16::from(p % W >= 600)).collect(),
        }
    }

    fn level<F: Fn(usize, f64, f64) -> Rgb + Sync>(scene: F) -> Option<SeamLevel> {
        SeamLevel::estimate(&halves(), 2, 64, false, &Scene(scene))
    }

    /// Row `y` of frame `i` after leveling.
    fn row(level: &SeamLevel, i: usize, y: u32, color: impl Fn(f64) -> Rgb) -> Vec<Rgb> {
        let mut rgb: Vec<f32> = (0..W).flat_map(|x| color(f64::from(x))).collect();
        level.apply(i, (0, y, W), &mut rgb);
        rgb.as_chunks::<3>().0.to_vec()
    }

    const SKY: Rgb = [0.15, 0.3, 0.5];

    #[test]
    fn a_step_in_the_sky_is_taken_up_and_fades_out_slowly() {
        let other = [0.17, 0.32, 0.5];
        let level = level(|i, _, _| [SKY, other][i]).unwrap();
        let (a, b) = (row(&level, 0, 400, |_| SKY), row(&level, 1, 400, |_| other));
        for c in 0..3 {
            let (before, after) = (other[c] - SKY[c], b[600][c] - a[599][c]);
            assert!(after.abs() <= before * 0.15, "{c}: {before} -> {after}");
            // Both give way, and nowhere is there a new step.
            for x in 100..599 {
                assert!((a[x + 1][c] - a[x][c]).abs() < 2e-4);
            }
            assert!(a[300][c] - SKY[c] < (a[599][c] - SKY[c]) * 0.7 + 1e-6);
        }
        assert!((a[599][0] - 0.16).abs() < 2e-3);
    }

    #[test]
    fn frames_that_agree_stay_as_they_are() {
        assert!(level(|_, _, y| SKY.map(|v| v + y as f32 * 1e-4)).is_none());
    }

    #[test]
    fn a_thing_that_only_one_frame_shows_changes_nothing() {
        // A dark object of one frame lies across the seam.
        let scene = |i: usize, _: f64, _: f64| if i == 0 { SKY } else { [0.05, 0.1, 0.1] };
        assert!(level(scene).is_none());
    }

    #[test]
    fn white_stays_white() {
        let level = level(|i, _, _| [SKY, SKY.map(|v| v * 1.15)][i]).unwrap();
        for i in 0..2 {
            assert!(row(&level, i, 400, |_| [1.0; 3])[600] == [1.0; 3]);
        }
    }

    #[test]
    fn a_smooth_sky_decides_over_the_textured_ground() {
        // The sky differs by a tenth, the ground below by as much the other way.
        let noise = |x: f64, y: f64| ((x * 12.9898 + y * 78.233).sin() * 43758.547).fract() as f32;
        let level = level(|i, x, y| {
            let gain = [1.0, if y < 400.0 { 1.1 } else { 0.9 }][i];
            let detail = if y < 400.0 {
                1.0
            } else {
                1.0 + 0.5 * noise(x, y)
            };
            SKY.map(|v| v * gain * detail)
        })
        .unwrap();
        let left = |y: u32| {
            let (a, b) = (row(&level, 0, y, |_| SKY), row(&level, 1, y, |_| SKY));
            (a[600][1] / b[600][1]).ln() / 1.1f32.ln()
        };
        assert!(left(200) > 0.8, "sky {}", left(200));
        assert!(left(600) < 0.2, "ground {}", left(600));
    }

    #[test]
    fn both_edges_of_a_full_turn_change_alike() {
        // The seam lies near the left edge, frame 0 goes on over the edge.
        let seam = SeamMap::LabelMap {
            width: W,
            height: H,
            labels: (0..W * H)
                .map(|p| u16::from((60..700).contains(&(p % W))))
                .collect(),
        };
        let scene = Scene(|i: usize, _: f64, _: f64| [SKY, SKY.map(|v| v * 1.1)][i]);
        let step = |wraps: bool| {
            let level = SeamLevel::estimate(&seam, 2, 64, wraps, &scene).unwrap();
            let row = row(&level, 0, 400, |_| SKY);
            (row[0][1] - row[W as usize - 1][1]).abs()
        };
        assert!(step(false) > 1e-3, "{}", step(false));
        assert!(step(true) < 2e-4, "{}", step(true));
    }
}
