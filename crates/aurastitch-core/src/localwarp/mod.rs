pub mod fit;
pub mod mesh;

use std::collections::BTreeMap;

pub use mesh::MeshWarp;

/// Bounds every singular value of the map Jacobian to [0.5, 1.5],
/// hence its determinant is positive and at least 0.25.
pub const MAX_DISPLACEMENT_GRADIENT: f64 = 0.5;

#[derive(Debug, Clone, Default)]
pub struct LocalWarpSet {
    by_image: BTreeMap<u32, MeshWarp>,
}

impl LocalWarpSet {
    pub fn new(meshes: impl IntoIterator<Item = MeshWarp>) -> Self {
        let mut by_image = BTreeMap::new();
        for m in meshes {
            by_image.insert(m.image_id, m);
        }
        Self { by_image }
    }

    pub fn get(&self, image_id: u32) -> Option<&MeshWarp> {
        self.by_image.get(&image_id)
    }

    pub fn meshes(&self) -> &BTreeMap<u32, MeshWarp> {
        &self.by_image
    }

    pub fn is_empty(&self) -> bool {
        self.by_image.is_empty()
    }

    /// Best-effort structural validation for cached/serialized warps.
    ///
    /// This intentionally returns a boolean to allow callers to treat invalid cached data
    /// as a cache miss without surfacing a hard error to users.
    pub fn validate_against(&self, out_w: u32, out_h: u32, n_images: usize) -> bool {
        let n_images_u32 = n_images as u32;
        for (&image_id, mesh) in &self.by_image {
            if image_id != mesh.image_id {
                return false;
            }
            if image_id >= n_images_u32 {
                return false;
            }
            if mesh.out_w != out_w || mesh.out_h != out_h {
                return false;
            }
            if mesh.nx == 0 || mesh.ny == 0 {
                return false;
            }
            let expected = (mesh.nx as usize)
                .saturating_mul(mesh.ny as usize)
                .saturating_mul(2);
            if mesh.disp.len() != expected {
                return false;
            }
            if mesh
                .max_displacement_gradient()
                .is_none_or(|g| g > MAX_DISPLACEMENT_GRADIENT)
            {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_against_accepts_well_formed_set() {
        let mesh = MeshWarp::zero(0, 32, 16, 2, 2);
        let set = LocalWarpSet::new([mesh]);
        assert!(set.validate_against(32, 16, 1));
    }

    #[test]
    fn validate_against_rejects_bad_dimensions_or_lengths() {
        let mut mesh = MeshWarp::zero(0, 32, 16, 2, 2);
        let set = LocalWarpSet::new([mesh.clone()]);
        assert!(!set.validate_against(64, 16, 1));

        mesh.disp.pop();
        let set2 = LocalWarpSet::new([mesh]);
        assert!(!set2.validate_against(32, 16, 1));
    }

    #[test]
    fn validate_rejects_fold_and_nonfinite_cached_warps() {
        let mut mesh = MeshWarp::zero(0, 11, 11, 2, 2);
        mesh.disp = vec![0.0, 0.0, -20.0, 0.0, 0.0, 0.0, -20.0, 0.0];
        assert!(!LocalWarpSet::new([mesh.clone()]).validate_against(11, 11, 1));
        mesh.bound_deformation(MAX_DISPLACEMENT_GRADIENT);
        assert!(LocalWarpSet::new([mesh.clone()]).validate_against(11, 11, 1));
        mesh.disp[0] = f32::NAN;
        assert!(!LocalWarpSet::new([mesh]).validate_against(11, 11, 1));
    }

    /// A degenerate axis (nx == 1 with ny >= 2, and the transpose) is treated
    /// as CONSTANT: `disp_at` must read only the existing column and never
    /// index a nonexistent second vertex (the last row previously indexed
    /// past the displacement buffer — a panic).
    #[test]
    fn degenerate_mesh_axis_is_constant_not_out_of_bounds() {
        // nx = 1, ny = 2: two rows, one column.
        let mut mesh = MeshWarp::zero(0, 32, 16, 1, 2);
        assert_eq!(mesh.disp.len(), 4);
        // Give the two vertices distinct displacements.
        mesh.disp.copy_from_slice(&[1.0, 2.0, 3.0, 4.0]);
        // Constant along the DEGENERATE x-axis: dx/dy at x=0 must equal the
        // values at x=31 for the same y (vertical interpolation still varies).
        for y in [0.0, 7.5, 15.0] {
            let (dx0, dy0) = mesh.disp_at(0.0, y);
            let (dx1, dy1) = mesh.disp_at(31.0, y);
            assert_eq!(dx0, dx1, "degenerate x-axis must be constant at y={y}");
            assert_eq!(dy0, dy1, "degenerate x-axis must be constant at y={y}");
        }
        // Row values are the real vertex values at the rows themselves.
        assert_eq!(mesh.disp_at(17.0, 0.0).0, 1.0);
        assert_eq!(mesh.disp_at(17.0, 15.0).0, 3.0);
        // Bottom row must not panic and must use row 1.
        let (dx, dy) = mesh.disp_at(31.0, 15.0);
        assert_eq!(dx, 3.0);
        assert_eq!(dy, 4.0);

        // Transpose: ny = 1, nx = 2.
        let mut mesh2 = MeshWarp::zero(0, 32, 16, 2, 1);
        mesh2.disp.copy_from_slice(&[5.0, 6.0, 7.0, 8.0]);
        for y in [0.0, 15.0] {
            for x in [0.0, 31.0] {
                let _ = mesh2.disp_at(x, y);
            }
        }
        let (dx, dy) = mesh2.disp_at(31.0, 15.0);
        assert_eq!(dx, 7.0);
        assert_eq!(dy, 8.0);
    }
}
