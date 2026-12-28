//! Stored camera solutions and the fingerprint of the inputs they were solved from.

use crate::{PanobellaProjectV1, ProjectOptimizeV1};

/// Fingerprint of everything a persisted camera solution was solved from:
/// canonical control points JSON, image ids/order, per-image content
/// identity (hash algorithm + digest), per-image lens-group
/// assignment, lens-group parameters,
/// viewpoint-correction flags, the `optimize` solve configuration
/// (self-calibration, fixed images, optimize toggles, grouping, viewpoint
/// axis), sequence pose locks/seeds, stereo settings, and metadata-placement
/// priors (all of these feed the bundle-adjustment solve, so editing any of
/// them must invalidate the stored poses). Consumers recompute this and
/// compare against `camera_solution.inputs_hash` to detect staleness.
///
/// The per-image identity is the `(hash_algorithm, content_hash)` pair: the
/// v1 prefix digest and the v2 full-content digest are different identities,
/// so the migration (re-hashing `sha256-first-1mb` images to
/// `sha256-full-v2` on load) invalidates stored solves exactly once, by
/// design. Images without a recorded content hash keep hashing their path
/// (and no algorithm term) so such projects keep their historical
/// fingerprint bytes.
///
/// Projects without lens groups derive them from the image metadata at solve
/// time, so there the metadata that shapes the groups is covered as well.
/// The embedded lens profile of a RAW image is covered as far as it bends
/// the decoded image.
///
/// Not covered, deliberately: `seam_constraints` (seam-stage only, per its
/// own contract) and render/photometric settings that never feed the solve.
/// That includes `raw_preprocess`: noise reduction, highlight recovery and
/// the red and blue scales leave the image geometry where it is, and a solve
/// run again at render time can be worse than the one `align` stored.
pub fn camera_solution_inputs_hash(project: &PanobellaProjectV1) -> String {
    camera_solution_inputs_hash_impl(project, InputsHashRevision::Current)
}

/// Whether the stored solution still holds for the photos that are included
/// (ADR-0063). It may know more photos than that: leaving one out keeps the
/// positions of the others. A photo without a pose, or any edited input of the
/// solve, makes it old. The fingerprint is always that of the whole project,
/// so including and leaving out photos does not touch it.
pub fn camera_solution_is_current(project: &PanobellaProjectV1) -> bool {
    let Some(solution) = project.camera_solution.as_ref() else {
        return false;
    };
    let ids: std::collections::BTreeSet<u32> = project.images.iter().map(|i| i.id).collect();
    // Version 2 = solver world is y-up (ADR-0011).
    solution.version == 2
        && solution.poses.keys().all(|id| ids.contains(id))
        && project
            .images
            .iter()
            .filter(|i| i.enabled)
            .all(|i| solution.poses.contains_key(&i.id))
        && solution.inputs_hash == camera_solution_inputs_hash(project)
}

/// Whether the stored solution was solved from exactly the included photos.
pub fn camera_solution_covers_exactly_the_included(project: &PanobellaProjectV1) -> bool {
    project.camera_solution.as_ref().is_some_and(|solution| {
        project
            .images
            .iter()
            .all(|i| i.enabled == solution.poses.contains_key(&i.id))
    })
}

/// What the fingerprint covered when a stored solution was written. The
/// older forms exist to recognize solutions that were fresh under them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputsHashRevision {
    /// The whole `optimize` block, vignetting settings included.
    WholeOptimize,
    /// Without the metadata that inferred lens groups come from.
    NoLensMetadata,
    /// Without the geometry of embedded lens profiles.
    NoEmbeddedProfiles,
    Current,
}

impl InputsHashRevision {
    pub(crate) const OLD: [Self; 3] = [
        Self::WholeOptimize,
        Self::NoLensMetadata,
        Self::NoEmbeddedProfiles,
    ];
}

pub(crate) fn camera_solution_inputs_hash_impl(
    project: &PanobellaProjectV1,
    revision: InputsHashRevision,
) -> String {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    match project.control_points.as_ref() {
        Some(cps) => {
            hasher.update(b"cps:");
            // ControlPoints serialization is canonical (struct field order,
            // Vec order) so the same set always hashes identically.
            hasher.update(serde_json::to_vec(cps).unwrap_or_else(|_| Vec::new()));
        }
        None => {
            hasher.update(b"cps:none");
        }
    }
    hasher.update(b";images:");
    for img in &project.images {
        hasher.update(img.id.to_le_bytes());
        hasher.update(b"=");
        match img.image.content_hash.as_deref() {
            Some(h) => {
                hasher.update(img.image.hash_algorithm.as_bytes());
                hasher.update(b"@");
                hasher.update(h.as_bytes());
            }
            None => hasher.update(img.image.path.to_string_lossy().as_bytes()),
        }
        hasher.update(b"=");
        // Per-image solve-affecting flags and lens-group assignment
        // (reassigning an image to another lens group changes the bearing
        // model it is solved with). The group id is delimiter-escaped: the
        // framing uses `=` and `;`, so an id containing either could
        // otherwise splice two distinct assignments into one identical
        // byte stream (ids without delimiters hash byte-identically to the
        // historical form, so existing fingerprints are untouched).
        hasher.update([u8::from(img.viewpoint_correction)]);
        match img.lens_group_id.as_deref() {
            Some(g) => hasher.update(escape_hash_field(g).as_bytes()),
            None => hasher.update(b"-"),
        }
        hasher.update(b";");
    }
    // Lens parameters shape the bearings the rotations were solved from.
    hasher.update(b";lens_groups:");
    hasher.update(serde_json::to_vec(&project.lens_groups).unwrap_or_else(|_| Vec::new()));
    if matches!(
        revision,
        InputsHashRevision::NoEmbeddedProfiles | InputsHashRevision::Current
    ) {
        if let Some(metadata) = inferred_lens_metadata_bytes(project) {
            hasher.update(b";lens_metadata:");
            hasher.update(metadata);
        }
    }
    if revision == InputsHashRevision::Current {
        if let Some(profiles) = embedded_profile_geometry_bytes(project) {
            hasher.update(b";embedded_profiles:");
            hasher.update(profiles);
        }
    }
    // The optimize configuration selects the solve itself (self-calibration
    // modes re-solve lens+pose jointly, optimize_viewpoint switches to the
    // translation-capable V2 path, fixed images pin poses): a stored
    // rotation-only solution must never survive an edit here.
    hasher.update(b";optimize:");
    let optimize = if revision == InputsHashRevision::WholeOptimize {
        serde_json::to_vec(&project.optimize).unwrap_or_default()
    } else {
        geometry_optimize_bytes(project.optimize.as_ref())
    };
    hasher.update(optimize);
    // Level-in-second-pass bakes a world
    // rotation derived from the straighten constraints into the stored poses,
    // so the constraints must invalidate the stored solution while that mode
    // is enabled. Gated on the flag so default-off projects keep their
    // historical hash bytes (and their stored solutions) unchanged.
    if project
        .optimize
        .as_ref()
        .is_some_and(|o| o.level_second_pass)
    {
        hasher.update(b";straighten:");
        hasher.update(
            serde_json::to_vec(&project.straighten_constraints).unwrap_or_else(|_| Vec::new()),
        );
    } else if project.metadata_placement.level_from_lines {
        // Explicit constraints take precedence over automatic image lines.
        let has_constraints = project
            .straighten_constraints
            .as_ref()
            .is_some_and(|lines| !lines.is_empty());
        hasher.update(b";line_level_explicit_constraints:");
        hasher.update([u8::from(has_constraints)]);
    }
    // Sequence pose locks / alignment-camera seeds shape the same solve.
    hasher.update(b";sequence:");
    hasher.update(serde_json::to_vec(&project.sequence).unwrap_or_else(|_| Vec::new()));
    // Stereo and metadata placement feed initial poses / viewpoint images.
    hasher.update(b";stereo:");
    hasher.update(serde_json::to_vec(&project.stereo).unwrap_or_else(|_| Vec::new()));
    hasher.update(b";metadata_placement:");
    hasher.update(serde_json::to_vec(&project.metadata_placement).unwrap_or_else(|_| Vec::new()));
    hex::encode(hasher.finalize())
}

/// Escape the framing delimiters (`\`, `=`, `;`) in a free-form id hashed
/// into the camera-solution inputs fingerprint. Ids without delimiters
/// pass through unchanged (so historical hash bytes are preserved); the
/// backslash itself is escaped first so the encoding is injective.
fn escape_hash_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '=' => out.push_str("\\e"),
            ';' => out.push_str("\\s"),
            _ => out.push(c),
        }
    }
    out
}

/// The metadata [`panobella_core::lens::grouping::infer_lens_groups`] reads:
/// lens and focal length pick the group, the field of view its starting
/// focal. `None` when the project has lens groups of its own or no such
/// metadata, which keeps the fingerprint of those projects as it was.
fn inferred_lens_metadata_bytes(project: &PanobellaProjectV1) -> Option<Vec<u8>> {
    if !project.lens_groups.is_empty() {
        return None;
    }
    let by_metadata = !project
        .optimize
        .as_ref()
        .is_some_and(|o| matches!(o.lens_grouping.as_str(), "single" | "dimensions"));
    let metadata: Vec<_> = project
        .images
        .iter()
        .map(|image| {
            // Loading a project fills an absent `exif` from the source
            // metadata; reading it the same way survives a save.
            let exif = image.exif.as_ref().or(image.source_metadata.as_ref())?;
            let lens = by_metadata
                .then(|| exif.lens_model.as_ref().map(|m| m.to_ascii_lowercase()))
                .flatten();
            let focal = by_metadata.then_some(exif.focal_length_mm).flatten();
            let fov = exif.fov_horiz_deg_35mm;
            (lens.is_some() || focal.is_some() || fov.is_some()).then_some((lens, focal, fov))
        })
        .collect();
    metadata
        .iter()
        .any(Option::is_some)
        .then(|| serde_json::to_vec(&metadata).unwrap_or_default())
}

/// The part of the embedded lens profiles that moves pixels when a RAW image
/// is decoded: the exact warp, which replaces the radial series, or that
/// series. `None` when no image has one.
fn embedded_profile_geometry_bytes(project: &PanobellaProjectV1) -> Option<Vec<u8>> {
    let geometry: Vec<_> = project
        .images
        .iter()
        .map(|image| {
            let profile = image.embedded_lens_profile.as_ref()?;
            if !panobella_core::raw::RawProcessor::is_raw(&image.image.path) {
                return None;
            }
            let warp = profile.rectilinear_warp.as_ref();
            let distortion = (warp.is_none() && !profile.distortion.is_empty())
                .then_some(profile.distortion.as_slice());
            (warp.is_some() || distortion.is_some()).then_some((warp, distortion))
        })
        .collect();
    geometry
        .iter()
        .any(Option::is_some)
        .then(|| serde_json::to_vec(&geometry).unwrap_or_default())
}

fn geometry_optimize_bytes(optimize: Option<&ProjectOptimizeV1>) -> Vec<u8> {
    let Some(optimize) = optimize else {
        return b"null".to_vec();
    };
    let default = ProjectOptimizeV1::default();
    let mut geometry = optimize.clone();
    geometry.vignetting = default.vignetting.clone();
    geometry.vignetting_terms = default.vignetting_terms;
    geometry.vignetting_lambda = default.vignetting_lambda;
    geometry.vignetting_anchor_weight = default.vignetting_anchor_weight;
    geometry.vignetting_smoothness_weight = default.vignetting_smoothness_weight;
    geometry.vignetting_monotone_weight = default.vignetting_monotone_weight;
    geometry.vignetting_endlimit = default.vignetting_endlimit;
    geometry.vignetting_endlimit_weight = default.vignetting_endlimit_weight;
    let bytes = serde_json::to_vec(&geometry).unwrap_or_default();
    // Creating an optimizer section for vignetting alone is common. Its
    // geometry defaults match the absent section.
    if bytes == serde_json::to_vec(&default).unwrap_or_default() {
        b"null".to_vec()
    } else {
        bytes
    }
}

/// Build a camera solution for `project` from solved poses: one per included
/// photo, in `project.images` order. Returns `None` when the pose count does
/// not match — the caller should simply skip persisting then.
pub fn build_camera_solution(
    project: &PanobellaProjectV1,
    cameras: &[panobella_core::types::CameraPose],
    solver: &str,
    mean_reprojection_error_px: f64,
) -> Option<panobella_core::observations::schema::ProjectCameraSolutionV1> {
    build_camera_solution_with_placement(project, cameras, solver, mean_reprojection_error_px, None)
}

/// [`build_camera_solution`] plus a deterministic metadata-placement
/// provenance summary (seeded priors + auto-level outcome) recorded on the
/// solution. Pass `None` for solves without metadata placement.
pub fn build_camera_solution_with_placement(
    project: &PanobellaProjectV1,
    cameras: &[panobella_core::types::CameraPose],
    solver: &str,
    mean_reprojection_error_px: f64,
    placement: Option<panobella_core::alignment::metadata_placement::MetadataPlacementSummary>,
) -> Option<panobella_core::observations::schema::ProjectCameraSolutionV1> {
    let included = || project.images.iter().filter(|i| i.enabled);
    if cameras.len() != included().count() || cameras.is_empty() {
        return None;
    }
    let poses = included()
        .zip(cameras.iter())
        .map(|(img, cam)| (img.id, cam.clone()))
        .collect::<std::collections::BTreeMap<_, _>>();
    Some(
        panobella_core::observations::schema::ProjectCameraSolutionV1 {
            // v2 = solver world frame is y-up (ADR-0011). v1 solutions carry
            // the pre-fix y-down frame and are rejected on reuse.
            version: 2,
            poses,
            inputs_hash: camera_solution_inputs_hash(project),
            mean_reprojection_error_px,
            solver: solver.to_string(),
            placement,
        },
    )
}

impl PanobellaProjectV1 {
    /// Clear the solved alignment ("Reset alignment"): the stored
    /// camera solution is dropped (the project returns to its pre-align
    /// placement); control points are kept. Undo participates via the
    /// caller's edit-response flow.
    pub fn reset_alignment(&mut self) {
        self.camera_solution = None;
    }
}
