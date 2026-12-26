//! Coarse-grid source-coordinate interpolation for the quality render warp.
//!
//! The exact warp evaluates, per output pixel and source image, the output
//! projection's inverse (trig-heavy) and the camera/lens projection. Both are
//! smooth inside one source image, so the quality
//! render projects only the nodes of a canvas-aligned grid
//! ([`WARP_GRID_STEP`] px) and interpolates the source coordinates of the
//! pixels between them bilinearly.
//!
//! Exactness guard per cell and image:
//! - all four corners must have a continuous (unbounded) projection, and
//!   the interpolation must agree with the exact projection within
//!   [`WARP_GRID_TOLERANCE_PX`] at the cell centre and at the midpoints of
//!   its top and left edges (the points where bilinear error peaks for a
//!   smooth map) — otherwise the cell projects every pixel exactly;
//! - cells whose corners all lie beyond the same image edge are skipped
//!   (bilinear interpolation is a convex combination, so no interpolated
//!   pixel can land inside), as are cells with no projectable corner or
//!   check point;
//! - interpolated coordinates get the same per-pixel image-bounds test as
//!   the exact projection;
//! - a cell that would project exactly is skipped when its directions all
//!   lie outside the image's viewing frustum (pinhole cameras without lens
//!   model or translation): every exact projection there misses the frame.
//!   Wide cylindrical canvases otherwise project most off-axis cells of
//!   every image pixel by pixel only to reject them, since the map is too
//!   curved there for the interpolation check.
//!
//! The grid is aligned to the output canvas (node `k` sits at
//! `min(k * step, out_w - 1)`), so every pixel's coordinate is independent of
//! the tile layout: resume, tile-size and worker-count invariance hold as
//! for the exact warp.

use nalgebra::{Matrix3, Vector3};

use crate::types::CameraPose;

/// Grid spacing in output pixels.
pub const WARP_GRID_STEP: u32 = 8;

/// Largest accepted deviation (source pixels, per axis) between the
/// interpolated and the exact source coordinate at a cell's check points.
pub const WARP_GRID_TOLERANCE_PX: f64 = 0.05;

/// Angular slack (radians) of the viewing-frustum skip, on top of the
/// cell's own angular radius: absorbs the rounding of the exact projection
/// at the frame edge.
const CONE_MARGIN_RAD: f64 = 1e-3;

/// Viewing frustum of a pinhole camera. A direction projects inside the
/// frame `[0, w-1] x [0, h-1]` only if it lies in front of the camera and on
/// the inner side of the four planes through the projection centre and the
/// frame edges (`|v.x| <= cx/f * v.z`, `|v.y| <= cy/f * v.z`).
struct ViewFrustum {
    /// Unit optical axis in world space.
    axis: Vector3<f64>,
    /// Unit inward normals of the four side planes in world space.
    sides: [Vector3<f64>; 4],
}

impl ViewFrustum {
    fn for_camera(rot: &Matrix3<f64>, cam: &CameraPose, w: u32, h: u32) -> Option<Self> {
        let f = cam.focal_length_px;
        if cam.lens.is_some() || cam.translation.is_some() || !f.is_finite() || f <= 0.0 {
            return None;
        }
        let a = (f64::from(w) - 1.0) * 0.5 / f;
        let b = (f64::from(h) - 1.0) * 0.5 / f;
        // The exact projection uses the camera vector v = R^T d, so a
        // camera-frame normal n tests d against the world normal R n.
        let world = |n: Vector3<f64>| (rot * n).normalize();
        Some(Self {
            axis: world(Vector3::new(0.0, 0.0, 1.0)),
            sides: [
                world(Vector3::new(1.0, 0.0, a)),
                world(Vector3::new(-1.0, 0.0, a)),
                world(Vector3::new(0.0, 1.0, b)),
                world(Vector3::new(0.0, -1.0, b)),
            ],
        })
    }

    /// `true` when no direction of the cell `cell` can reach the frustum:
    /// the whole cell lies behind the camera or beyond one side plane.
    fn misses(&self, cell: &CellCone) -> bool {
        let below = |n: &Vector3<f64>| cell.centre.dot(n) < -cell.sin_slack;
        below(&self.axis) || self.sides.iter().any(below)
    }
}

/// Angular extent of one grid cell in world space, shared by every image's
/// [`ViewFrustum::misses`] test: a direction of the cell lies within
/// `asin(sin_slack)` of `centre`. The cell's angular radius (to its corners
/// and edge midpoints) is padded by half, since within an 8 px cell the
/// direction map is near-linear and the farthest pixel from the centre sits
/// at or very near a corner, plus [`CONE_MARGIN_RAD`] for the projection's
/// rounding at the frame edge. A cell lies beyond a plane through the origin
/// with unit normal `n` when `centre . n < -sin_slack`.
#[derive(Clone, Copy)]
struct CellCone {
    centre: Vector3<f64>,
    sin_slack: f64,
}

impl CellCone {
    fn new(centre: &Vector3<f64>, rim: &[Vector3<f64>]) -> Option<Self> {
        let n = centre.norm();
        if !(n > 0.0 && n.is_finite()) {
            return None;
        }
        let c = centre / n;
        let mut radius = 0.0f64;
        for d in rim {
            let m = d.norm();
            if !(m > 0.0 && m.is_finite()) {
                return None;
            }
            radius = radius.max((c.dot(d) / m).clamp(-1.0, 1.0).acos());
        }
        let slack = (1.5 * radius + CONE_MARGIN_RAD).min(std::f64::consts::FRAC_PI_2);
        Some(Self {
            centre: c,
            sin_slack: slack.sin(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CellMode {
    /// No pixel of the cell can sample this image.
    Skip,
    /// Interpolate the source coordinate from the cell corners.
    Interp,
    /// Project every pixel exactly.
    Exact,
}

/// One axis of the canvas-aligned node lattice restricted to a tile.
///
/// Canvas cell `c` spans nodes `c` and `c + 1` (node `k` at
/// `min(k * step, last)`); a coordinate belongs to cell
/// `min(v / step, canvas_cells - 1)`, so the pixel on the last node joins the
/// last full cell in every tile that contains it.
#[derive(Clone, Copy, Debug)]
struct Axis {
    /// Canvas index of the tile's first node.
    k0: u32,
    /// Number of nodes in the tile (>= 2).
    nodes: u32,
    last: u32,
    canvas_cells: u32,
}

impl Axis {
    fn new(start: u32, len: u32, extent: u32) -> Self {
        let step = WARP_GRID_STEP;
        let last = extent.saturating_sub(1);
        let canvas_cells = last.div_ceil(step).max(1);
        let cell = |v: u32| (v / step).min(canvas_cells - 1);
        let end = (start + len.max(1) - 1).min(last);
        let k0 = cell(start.min(last));
        let k1 = cell(end) + 1;
        Self {
            k0,
            nodes: k1 - k0 + 1,
            last,
            canvas_cells,
        }
    }

    /// Output coordinate of the `j`-th node of this tile.
    fn coord(&self, j: u32) -> u32 {
        ((self.k0 + j) * WARP_GRID_STEP).min(self.last)
    }

    fn cells(&self) -> u32 {
        self.nodes - 1
    }

    /// `(cell index, interpolation parameter)` of an output coordinate.
    fn locate(&self, v: u32) -> (u32, f64) {
        let c = (v / WARP_GRID_STEP).min(self.canvas_cells - 1) - self.k0;
        let a = self.coord(c);
        let b = self.coord(c + 1);
        let t = if b > a {
            f64::from(v - a) / f64::from(b - a)
        } else {
            0.0
        };
        (c, t)
    }
}

/// A cell check point: output pixel and its exact output direction.
type CheckPoint = (u32, u32, Vector3<f64>);

/// A pixel's cell and interpolation parameters ([`WarpGrid::pixel`]).
#[derive(Clone, Copy, Debug)]
pub struct GridPixel {
    cell: usize,
    node: usize,
    tx: f64,
    ty: f64,
}

/// Per-tile interpolation grid for all source images.
pub struct WarpGrid {
    ax: Axis,
    ay: Axis,
    /// Per image: node source coordinates, row-major `ay.nodes x ax.nodes`.
    nodes: Vec<Vec<Option<(f64, f64)>>>,
    /// Per image: cell modes, row-major `ay.cells() x ax.cells()`.
    modes: Vec<Vec<CellMode>>,
}

pub struct WarpGridInputs<'a> {
    pub rots: &'a [Matrix3<f64>],
    pub cameras: &'a [CameraPose],
    pub dims: &'a [(u32, u32)],
    pub plane_axis: &'a str,
}

impl WarpGrid {
    /// Build the grid for the tile `[x0, x0 + w) x [y0, y0 + h)` of an
    /// `out_w x out_h` canvas. `wdir(x, y)` is the exact per-pixel output
    /// direction (the same function the exact warp uses).
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        inputs: &WarpGridInputs<'_>,
        n: usize,
        x0: u32,
        y0: u32,
        w: u32,
        h: u32,
        out_w: u32,
        out_h: u32,
        wdir: impl Fn(u32, u32) -> Vector3<f64>,
    ) -> Self {
        Self::build_subset(inputs, n, |_| true, x0, y0, w, h, out_w, out_h, wdir)
    }

    /// [`Self::build`] for the images with `wanted(img)` only: the others
    /// get no nodes and every cell [`CellMode::Skip`] (callers must not
    /// query them). Wanted images get exactly the grid `build` makes.
    #[allow(clippy::too_many_arguments)]
    pub fn build_subset(
        inputs: &WarpGridInputs<'_>,
        n: usize,
        wanted: impl Fn(usize) -> bool,
        x0: u32,
        y0: u32,
        w: u32,
        h: u32,
        out_w: u32,
        out_h: u32,
        wdir: impl Fn(u32, u32) -> Vector3<f64>,
    ) -> Self {
        let wanted: Vec<bool> = (0..n).map(wanted).collect();
        let ax = Axis::new(x0, w, out_w);
        let ay = Axis::new(y0, h, out_h);
        let nx = ax.nodes as usize;
        let ny = ay.nodes as usize;
        let node_dirs: Vec<Vector3<f64>> = (0..ny)
            .flat_map(|j| (0..nx).map(move |i| (i, j)))
            .map(|(i, j)| wdir(ax.coord(i as u32), ay.coord(j as u32)))
            .collect();
        let project = |img: usize, d: Vector3<f64>| {
            let (iw, ih) = inputs.dims[img];
            super::project_world_dir_to_pixel_unbounded(
                &inputs.rots[img],
                &inputs.cameras[img],
                iw,
                ih,
                d,
                inputs.plane_axis,
            )
        };
        let nodes: Vec<Vec<Option<(f64, f64)>>> = (0..n)
            .map(|img| {
                if wanted[img] {
                    node_dirs.iter().map(|&d| project(img, d)).collect()
                } else {
                    Vec::new()
                }
            })
            .collect();

        // Check-point directions per cell, computed on first use and shared
        // by all images.
        let cx = ax.cells() as usize;
        let cy = ay.cells() as usize;
        let mut checks: Vec<Option<[CheckPoint; 3]>> = vec![None; cx * cy];
        // Per cell: its angular extent for the frustum skip (computed on
        // first use; `None` inside when the directions are degenerate).
        let mut cones: Vec<Option<Option<CellCone>>> = vec![None; cx * cy];
        let mut modes = vec![vec![CellMode::Skip; cx * cy]; n];
        // Cell centre and top/left edge midpoints, with their directions.
        let check_points = |i: usize, j: usize| {
            let (xa, xb) = (ax.coord(i as u32), ax.coord(i as u32 + 1));
            let (ya, yb) = (ay.coord(j as u32), ay.coord(j as u32 + 1));
            let (xm, ym) = (xa + (xb - xa) / 2, ya + (yb - ya) / 2);
            [(xm, ym), (xm, ya), (xa, ym)].map(|(x, y)| (x, y, wdir(x, y)))
        };
        for (img, img_modes) in modes.iter_mut().enumerate() {
            if !wanted[img] {
                continue;
            }
            let (iw, ih) = inputs.dims[img];
            let (max_x, max_y) = (
                f64::from(iw.saturating_sub(1)),
                f64::from(ih.saturating_sub(1)),
            );
            let frustum = ViewFrustum::for_camera(&inputs.rots[img], &inputs.cameras[img], iw, ih);
            let node = |i: usize, j: usize| nodes[img][j * nx + i];
            for j in 0..cy {
                for i in 0..cx {
                    let corners = [
                        node(i, j),
                        node(i + 1, j),
                        node(i, j + 1),
                        node(i + 1, j + 1),
                    ];
                    let all = corners.iter().all(Option::is_some);
                    // Whether the whole cell misses this image's frustum,
                    // so every exact projection in it misses the frame.
                    macro_rules! misses {
                        () => {
                            frustum.as_ref().is_some_and(|frustum| {
                                let cone = cones[j * cx + i].get_or_insert_with(|| {
                                    let pts = checks[j * cx + i]
                                        .get_or_insert_with(|| check_points(i, j));
                                    CellCone::new(
                                        &pts[0].2,
                                        &[
                                            node_dirs[j * nx + i],
                                            node_dirs[j * nx + i + 1],
                                            node_dirs[(j + 1) * nx + i],
                                            node_dirs[(j + 1) * nx + i + 1],
                                            pts[1].2,
                                            pts[2].2,
                                        ],
                                    )
                                });
                                cone.as_ref().is_some_and(|cone| frustum.misses(cone))
                            })
                        };
                    }
                    let mode = if all {
                        let c = corners.map(|p| p.unwrap());
                        let beyond = c.iter().all(|p| p.0 < 0.0)
                            || c.iter().all(|p| p.1 < 0.0)
                            || c.iter().all(|p| p.0 > max_x)
                            || c.iter().all(|p| p.1 > max_y);
                        // The convexity argument only holds where the map is
                        // near-linear, so a beyond-the-edge cell is skipped
                        // only after the same accuracy check as an
                        // interpolated cell (vedutismo with a view offset
                        // bends enough to bring a cell's interior back into
                        // the frame).
                        // A beyond-the-edge cell can only end up skipped or
                        // exact, and an exact cell outside the frustum is
                        // skipped below: decide it without the check
                        // projections.
                        if beyond && misses!() {
                            img_modes[j * cx + i] = CellMode::Skip;
                            continue;
                        }
                        let pts = checks[j * cx + i].get_or_insert_with(|| check_points(i, j));
                        let ok = pts.iter().all(|&(x, y, d)| {
                            let Some((ex, ey)) = project(img, d) else {
                                return false;
                            };
                            let (_, tx) = ax.locate(x);
                            let (_, ty) = ay.locate(y);
                            let (ix, iy) = bilerp(&c, tx, ty);
                            (ix - ex).abs() <= WARP_GRID_TOLERANCE_PX
                                && (iy - ey).abs() <= WARP_GRID_TOLERANCE_PX
                        });
                        match (ok, beyond) {
                            (false, _) => CellMode::Exact,
                            (true, true) => CellMode::Skip,
                            (true, false) => CellMode::Interp,
                        }
                    } else if misses!() {
                        // Exact or skipped below, either way: skipped.
                        CellMode::Skip
                    } else if corners.iter().any(Option::is_some) {
                        CellMode::Exact
                    } else {
                        // No projectable corner: exact only if a check point
                        // projects (the image could poke into the cell).
                        let pts = checks[j * cx + i].get_or_insert_with(|| check_points(i, j));
                        if pts.iter().any(|&(_, _, d)| project(img, d).is_some()) {
                            CellMode::Exact
                        } else {
                            CellMode::Skip
                        }
                    };
                    let mode = if mode == CellMode::Exact && misses!() {
                        CellMode::Skip
                    } else {
                        mode
                    };
                    img_modes[j * cx + i] = mode;
                }
            }
        }
        Self {
            ax,
            ay,
            nodes,
            modes,
        }
    }

    /// `true` when the grid was built for image `img` (see
    /// [`Self::build_subset`]).
    #[inline]
    pub fn has_image(&self, img: usize) -> bool {
        self.nodes.get(img).is_some_and(|n| !n.is_empty())
    }

    /// Whether any pixel of the tile can sample image `img` (some cell is
    /// not [`CellMode::Skip`]). When false, [`Self::source_xy_at`] returns
    /// `None` for every pixel, so callers may drop the image for the tile.
    pub fn samples_image(&self, img: usize) -> bool {
        self.modes
            .get(img)
            .is_some_and(|modes| modes.iter().any(|&mode| mode != CellMode::Skip))
    }

    /// Locate output pixel `(x, y)` (inside the tile) once; the result
    /// serves every image's [`Self::source_xy_at`].
    #[inline]
    pub fn pixel(&self, x: u32, y: u32) -> GridPixel {
        let (i, tx) = self.ax.locate(x);
        let (j, ty) = self.ay.locate(y);
        let (i, j) = (i as usize, j as usize);
        GridPixel {
            cell: j * self.ax.cells() as usize + i,
            node: j * self.ax.nodes as usize + i,
            tx,
            ty,
        }
    }

    /// How a located pixel samples image `img`, with the interpolated
    /// (unbounded) coordinate for [`CellMode::Interp`].
    #[inline]
    pub fn lookup_at(&self, px: &GridPixel, img: usize) -> (CellMode, (f64, f64)) {
        let mode = self.modes[img][px.cell];
        if mode != CellMode::Interp {
            return (mode, (0.0, 0.0));
        }
        let nx = self.ax.nodes as usize;
        let n = &self.nodes[img];
        let k = px.node;
        let c = [
            n[k].unwrap(),
            n[k + 1].unwrap(),
            n[k + nx].unwrap(),
            n[k + nx + 1].unwrap(),
        ];
        (mode, bilerp(&c, px.tx, px.ty))
    }
}

impl WarpGrid {
    /// The source coordinate of output pixel `(x, y)` in image `img`
    /// (`img_w x img_h`), or `None` when the pixel does not sample it — the
    /// grid counterpart of the exact bounded projection `exact`.
    ///
    /// Interpolated coordinates within [`WARP_GRID_TOLERANCE_PX`] of the
    /// image bounds take the exact projection, so the coverage decision
    /// (sample or not) is the exact warp's at every pixel.
    #[inline]
    pub fn source_xy(
        &self,
        img: usize,
        x: u32,
        y: u32,
        img_w: u32,
        img_h: u32,
        exact: impl FnOnce() -> Option<(f64, f64)>,
    ) -> Option<(f64, f64)> {
        self.source_xy_at(&self.pixel(x, y), img, img_w, img_h, exact)
    }

    /// [`Self::source_xy`] for a pixel located with [`Self::pixel`].
    #[inline]
    pub fn source_xy_at(
        &self,
        px: &GridPixel,
        img: usize,
        img_w: u32,
        img_h: u32,
        exact: impl FnOnce() -> Option<(f64, f64)>,
    ) -> Option<(f64, f64)> {
        match self.lookup_at(px, img) {
            (CellMode::Skip, _) => None,
            (CellMode::Exact, _) => exact(),
            (CellMode::Interp, xy) => bounded_or_exact(xy, img_w, img_h, exact),
        }
    }

    /// Cell `(ci, cj)` and the interpolation parameter of every work-tile
    /// column (`x0..x0 + w`) and row (`y0..y0 + h`): the same
    /// [`Self::pixel`] decomposition, once per column and row.
    pub fn locate_columns(&self, x0: u32, w: u32) -> Vec<(u32, f64)> {
        (x0..x0 + w).map(|x| self.ax.locate(x)).collect()
    }

    /// Row counterpart of [`Self::locate_columns`].
    pub fn locate_rows(&self, y0: u32, h: u32) -> Vec<(u32, f64)> {
        (y0..y0 + h).map(|y| self.ay.locate(y)).collect()
    }

    /// Image `img`'s mode and corner nodes in cell `(ci, cj)`, read once
    /// for every pixel of the cell ([`Self::cell_source_xy`]).
    #[inline]
    pub fn cell(&self, img: usize, ci: u32, cj: u32) -> GridCell {
        let (ci, cj) = (ci as usize, cj as usize);
        let mode = self.modes[img][cj * self.ax.cells() as usize + ci];
        let corners = if mode == CellMode::Interp {
            let nx = self.ax.nodes as usize;
            let n = &self.nodes[img];
            let k = cj * nx + ci;
            [
                n[k].unwrap(),
                n[k + 1].unwrap(),
                n[k + nx].unwrap(),
                n[k + nx + 1].unwrap(),
            ]
        } else {
            [(0.0, 0.0); 4]
        };
        GridCell { mode, corners }
    }

    /// [`Self::source_xy_at`] for a pixel of `cell` at interpolation
    /// parameters `(tx, ty)`: the same mode, the same interpolated
    /// coordinate and the same bounds rule, so the same result.
    #[inline]
    pub fn cell_source_xy(
        cell: &GridCell,
        tx: f64,
        ty: f64,
        img_w: u32,
        img_h: u32,
        exact: impl FnOnce() -> Option<(f64, f64)>,
    ) -> Option<(f64, f64)> {
        match cell.mode {
            CellMode::Skip => None,
            CellMode::Exact => exact(),
            CellMode::Interp => {
                bounded_or_exact(bilerp(&cell.corners, tx, ty), img_w, img_h, exact)
            }
        }
    }
}

/// One image's grid cell ([`WarpGrid::cell`]).
#[derive(Clone, Copy, Debug)]
pub struct GridCell {
    mode: CellMode,
    corners: [(f64, f64); 4],
}

impl GridCell {
    /// The cell never samples its image.
    #[inline]
    pub fn skips(&self) -> bool {
        self.mode == CellMode::Skip
    }

    /// The same cell with its corners moved to `corners` (source
    /// coordinates), for a map that is bent on top of the projection.
    pub(crate) fn moved(self, corners: [Option<(f64, f64)>; 4]) -> Self {
        match (self.mode, corners) {
            (CellMode::Interp, [Some(a), Some(b), Some(c), Some(d)]) => Self {
                mode: CellMode::Interp,
                corners: [a, b, c, d],
            },
            (CellMode::Skip, _) => self,
            _ => Self {
                mode: CellMode::Exact,
                ..self
            },
        }
    }
}

/// Interpolated coordinates within [`WARP_GRID_TOLERANCE_PX`] of the image
/// bounds take the exact projection.
#[inline]
fn bounded_or_exact(
    (sx, sy): (f64, f64),
    img_w: u32,
    img_h: u32,
    exact: impl FnOnce() -> Option<(f64, f64)>,
) -> Option<(f64, f64)> {
    let m = WARP_GRID_TOLERANCE_PX;
    let (max_x, max_y) = (f64::from(img_w - 1), f64::from(img_h - 1));
    if sx >= m && sy >= m && sx <= max_x - m && sy <= max_y - m {
        Some((sx, sy))
    } else if sx < -m || sy < -m || sx > max_x + m || sy > max_y + m {
        None
    } else {
        exact()
    }
}

#[inline]
fn bilerp(c: &[(f64, f64); 4], tx: f64, ty: f64) -> (f64, f64) {
    let top = (
        c[0].0 + (c[1].0 - c[0].0) * tx,
        c[0].1 + (c[1].1 - c[0].1) * tx,
    );
    let bot = (
        c[2].0 + (c[3].0 - c[2].0) * tx,
        c[2].1 + (c[3].1 - c[2].1) * tx,
    );
    (top.0 + (bot.0 - top.0) * ty, top.1 + (bot.1 - top.1) * ty)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yaw_pitch(yaw_deg: f64, pitch_deg: f64) -> Matrix3<f64> {
        let (y, p) = (yaw_deg.to_radians(), pitch_deg.to_radians());
        let ry = Matrix3::new(y.cos(), 0.0, y.sin(), 0.0, 1.0, 0.0, -y.sin(), 0.0, y.cos());
        let rx = Matrix3::new(1.0, 0.0, 0.0, 0.0, p.cos(), -p.sin(), 0.0, p.sin(), p.cos());
        ry * rx
    }

    fn camera(rot: &Matrix3<f64>, focal: f64) -> CameraPose {
        CameraPose {
            rotation: [
                [rot[(0, 0)], rot[(0, 1)], rot[(0, 2)]],
                [rot[(1, 0)], rot[(1, 1)], rot[(1, 2)]],
                [rot[(2, 0)], rot[(2, 1)], rot[(2, 2)]],
            ],
            focal_length_px: focal,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    /// Grid vs exact warp over a whole equirectangular canvas, including
    /// the poles and a camera pitched into them: identical coverage at
    /// every pixel, coordinates within twice the check tolerance, and the
    /// same result for every tiling.
    #[test]
    fn grid_matches_the_exact_warp_and_ignores_the_tiling() {
        // About one source pixel per output pixel (2*pi*focal wide), as in
        // real renders.
        let (out_w, out_h) = (1008u32, 504u32);
        let rots = vec![
            yaw_pitch(0.0, 0.0),
            yaw_pitch(70.0, 10.0),
            yaw_pitch(-40.0, 75.0),
        ];
        let cameras: Vec<CameraPose> = rots.iter().map(|r| camera(r, 160.0)).collect();
        let dims = vec![(240u32, 160u32), (256, 192), (200, 200)];
        let inputs = WarpGridInputs {
            rots: &rots,
            cameras: &cameras,
            dims: &dims,
            plane_axis: "z",
        };
        let wdir = |x: u32, y: u32| {
            super::super::world_direction_for_output(
                crate::types::Projection::Spherical,
                out_w,
                out_h,
                x,
                y,
            )
        };
        let exact = |i: usize, x: u32, y: u32| {
            super::super::project_world_dir_to_pixel(
                &rots[i],
                &cameras[i],
                dims[i].0,
                dims[i].1,
                wdir(x, y),
                "z",
            )
        };
        let full = WarpGrid::build(&inputs, 3, 0, 0, out_w, out_h, out_w, out_h, wdir);
        let mut interpolated = 0usize;
        for y in 0..out_h {
            for x in 0..out_w {
                for (i, &(iw, ih)) in dims.iter().enumerate() {
                    let want = exact(i, x, y);
                    let got = full.source_xy(i, x, y, iw, ih, || exact(i, x, y));
                    assert_eq!(
                        want.is_some(),
                        got.is_some(),
                        "coverage image {i} at ({x},{y})"
                    );
                    if let (Some(a), Some(b)) = (want, got) {
                        assert!(
                            (a.0 - b.0).abs() <= 2.0 * WARP_GRID_TOLERANCE_PX
                                && (a.1 - b.1).abs() <= 2.0 * WARP_GRID_TOLERANCE_PX,
                            "image {i} at ({x},{y}): exact {a:?} grid {b:?}"
                        );
                        interpolated += usize::from(a != b);
                    }
                }
            }
        }
        assert!(interpolated > 60_000, "grid barely used: {interpolated}");
        for &(tw, th) in &[(64u32, 64u32), (100, 37), (1008, 13)] {
            for ty in (0..out_h).step_by(th as usize) {
                for tx in (0..out_w).step_by(tw as usize) {
                    let (w, h) = (tw.min(out_w - tx), th.min(out_h - ty));
                    let tile = WarpGrid::build(&inputs, 3, tx, ty, w, h, out_w, out_h, wdir);
                    for y in ty..ty + h {
                        for x in tx..tx + w {
                            for (i, &(iw, ih)) in dims.iter().enumerate() {
                                assert_eq!(
                                    tile.source_xy(i, x, y, iw, ih, || exact(i, x, y)),
                                    full.source_xy(i, x, y, iw, ih, || exact(i, x, y)),
                                    "tile {tw}x{th} image {i} at ({x},{y})"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// A wide cylindrical canvas: most cells lie far off each camera's axis,
    /// where the direction map is too curved to interpolate. The viewing
    /// frustum skips them with exactly the exact warp's coverage (it misses
    /// the frame there), so only cells near the frame stay exact.
    #[test]
    fn cell_major_lookup_matches_the_pixel_lookup() {
        let (out_w, out_h) = (1440u32, 360u32);
        let rots: Vec<_> = [0.0, 55.0, 110.0, 170.0, -100.0]
            .iter()
            .map(|&yaw| yaw_pitch(yaw, 4.0))
            .collect();
        let cameras: Vec<CameraPose> = rots.iter().map(|r| camera(r, 230.0)).collect();
        let dims = vec![(300u32, 400u32); rots.len()];
        let inputs = WarpGridInputs {
            rots: &rots,
            cameras: &cameras,
            dims: &dims,
            plane_axis: "z",
        };
        let wdir = |x: u32, y: u32| {
            super::super::world_direction_for_output(
                crate::types::Projection::Cylindrical,
                out_w,
                out_h,
                x,
                y,
            )
        };
        let exact = |i: usize, x: u32, y: u32| {
            super::super::project_world_dir_to_pixel(
                &rots[i],
                &cameras[i],
                dims[i].0,
                dims[i].1,
                wdir(x, y),
                "z",
            )
        };
        // A tile that ends inside the last (wider) canvas cell.
        let (x0, y0, w, h) = (1100u32, 37u32, 340u32, 323u32);
        let grid = WarpGrid::build(&inputs, rots.len(), x0, y0, w, h, out_w, out_h, wdir);
        let (cols, rows) = (grid.locate_columns(x0, w), grid.locate_rows(y0, h));
        let mut modes = [0usize; 3];
        for (i, &(iw, ih)) in dims.iter().enumerate() {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let (ci, tx) = cols[(x - x0) as usize];
                    let (cj, ty) = rows[(y - y0) as usize];
                    let cell = grid.cell(i, ci, cj);
                    modes[cell.mode as usize] += 1;
                    let px = grid.pixel(x, y);
                    assert_eq!(
                        WarpGrid::cell_source_xy(&cell, tx, ty, iw, ih, || exact(i, x, y)),
                        grid.source_xy_at(&px, i, iw, ih, || exact(i, x, y)),
                        "image {i} at ({x},{y})"
                    );
                }
            }
        }
        assert!(
            modes.iter().all(|&m| m > 0),
            "every mode exercised: {modes:?}"
        );
    }

    #[test]
    fn off_axis_cells_of_a_wide_cylinder_skip_with_exact_coverage() {
        let (out_w, out_h) = (1440u32, 360u32);
        let rots: Vec<_> = [0.0, 55.0, 110.0, 170.0, -100.0]
            .iter()
            .map(|&yaw| yaw_pitch(yaw, 4.0))
            .collect();
        let cameras: Vec<CameraPose> = rots.iter().map(|r| camera(r, 230.0)).collect();
        let dims = vec![(300u32, 400u32); rots.len()];
        let inputs = WarpGridInputs {
            rots: &rots,
            cameras: &cameras,
            dims: &dims,
            plane_axis: "z",
        };
        let wdir = |x: u32, y: u32| {
            super::super::world_direction_for_output(
                crate::types::Projection::Cylindrical,
                out_w,
                out_h,
                x,
                y,
            )
        };
        let exact = |i: usize, x: u32, y: u32| {
            super::super::project_world_dir_to_pixel(
                &rots[i],
                &cameras[i],
                dims[i].0,
                dims[i].1,
                wdir(x, y),
                "z",
            )
        };
        let n = rots.len();
        let full = WarpGrid::build(&inputs, n, 0, 0, out_w, out_h, out_w, out_h, wdir);
        for y in 0..out_h {
            for x in 0..out_w {
                for (i, &(iw, ih)) in dims.iter().enumerate() {
                    assert_eq!(
                        exact(i, x, y).is_some(),
                        full.source_xy(i, x, y, iw, ih, || exact(i, x, y)).is_some(),
                        "coverage image {i} at ({x},{y})"
                    );
                }
            }
        }
        let count = |mode| {
            full.modes
                .iter()
                .map(|m| m.iter().filter(|&&c| c == mode).count())
                .sum::<usize>()
        };
        let (exact_cells, interp_cells) = (count(CellMode::Exact), count(CellMode::Interp));
        // Only cells along the (curved) frame edges stay exact: 1379 here,
        // against 14111 without the frustum skip.
        assert!(
            exact_cells * 4 < interp_cells,
            "exact {exact_cells} interp {interp_cells}"
        );
        for &(tw, th) in &[(200u32, 96u32), (1440, 40)] {
            for ty in (0..out_h).step_by(th as usize) {
                for tx in (0..out_w).step_by(tw as usize) {
                    let (w, h) = (tw.min(out_w - tx), th.min(out_h - ty));
                    let tile = WarpGrid::build(&inputs, n, tx, ty, w, h, out_w, out_h, wdir);
                    for y in ty..ty + h {
                        for x in tx..tx + w {
                            for (i, &(iw, ih)) in dims.iter().enumerate() {
                                assert_eq!(
                                    tile.source_xy(i, x, y, iw, ih, || exact(i, x, y)),
                                    full.source_xy(i, x, y, iw, ih, || exact(i, x, y)),
                                    "tile {tw}x{th} image {i} at ({x},{y})"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn axis_nodes_are_canvas_aligned_and_cover_the_tile() {
        for &(extent, start, len) in &[
            (100u32, 0u32, 100u32),
            (100, 13, 40),
            (100, 96, 4),
            (97, 90, 7),
            (9, 0, 9),
            (8, 0, 8),
            (2, 0, 2),
            (1, 0, 1),
            (64, 56, 8),
            (65, 64, 1),
            (65, 60, 5),
        ] {
            let a = Axis::new(start, len, extent);
            assert!(a.nodes >= 2);
            assert!(a.coord(0) <= start, "{extent} {start} {len}");
            assert!(
                a.coord(a.nodes - 1) >= start + len - 1,
                "{extent} {start} {len}"
            );
            for j in 0..a.nodes {
                let c = a.coord(j);
                assert!(c == extent - 1 || c.is_multiple_of(8));
            }
            let full = Axis::new(0, extent, extent);
            for v in start..start + len {
                let (c, t) = a.locate(v);
                assert!(c < a.cells());
                assert!((0.0..=1.0).contains(&t));
                let (lo, hi) = (a.coord(c), a.coord(c + 1));
                assert!(lo <= v && v <= hi.max(lo));
                // Tile-independent: the same pixel lands at the same canvas
                // coordinate in any tile that contains it.
                let (fc, ft) = full.locate(v);
                assert_eq!((full.coord(fc), ft), (lo, t), "{extent} {start} {len} {v}");
            }
        }
    }
}
