//! Storing and rebasing the paths inside a project.

use std::path::PathBuf;

use crate::PanobellaProjectV1;

/// Resolve `p` (absolute, or relative to the process CWD) into a path stored
/// in a project file at `project_dir`, so the pipeline's project-dir-relative
/// resolution finds the same file the caller meant (AGENTS: "align
/// relativizes image paths to the project dir"). Shared by the CLI and the
/// SDK (`create_project_from_images` previously stored CWD-relative input
/// paths verbatim, which broke whenever the CWD differed from the project
/// dir).
pub fn project_rel_path(project_dir: &std::path::Path, p: &std::path::Path) -> PathBuf {
    // Save As can target a directory that does not exist yet. Resolve its
    // existing prefix too: mixing /var and /private/var on macOS (or any
    // symlinked parent) produces a relative path with the wrong depth.
    fn canonicalize_prefix(path: PathBuf) -> PathBuf {
        for ancestor in path.ancestors() {
            if let Ok(base) = std::fs::canonicalize(ancestor) {
                if let Ok(suffix) = path.strip_prefix(ancestor) {
                    return base.join(suffix);
                }
            }
        }
        path
    }
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    };
    let abs = canonicalize_prefix(abs);
    let project_dir_abs = if project_dir.is_absolute() {
        project_dir.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(project_dir))
            .unwrap_or_else(|_| project_dir.to_path_buf())
    };
    let project_dir_abs = canonicalize_prefix(project_dir_abs);
    diff_paths(&abs, &project_dir_abs).unwrap_or(abs)
}

/// Rebase every project-relative asset path from `from_dir` to `to_dir`
/// (both resolved against the CWD like `project_rel_path`). Covers masks,
/// seam-constraint sidecars, the OCIO config reference, and patch layer
/// assets. References keep pointing at the SAME files; this does not move or
/// copy assets. Missing assets retain their original target too. Used when a project is cloned to a new
/// directory (video per-frame jobs, headless runs) so sidecar assets resolve
/// against the NEW project directory instead of silently dropping.
pub fn rebase_project_asset_paths(
    project: &mut PanobellaProjectV1,
    from_dir: &std::path::Path,
    to_dir: &std::path::Path,
) {
    fn rebase(p: &PathBuf, from_dir: &std::path::Path, to_dir: &std::path::Path) -> PathBuf {
        if p.is_absolute() {
            return p.clone();
        }
        project_rel_path(to_dir, &from_dir.join(p))
    }

    for img in &mut project.images {
        // Image paths are content-addressed by the pipeline's refresh; they
        // are re-based too so a cloned project still finds its sources.
        img.image.path = rebase(&img.image.path, from_dir, to_dir);
    }
    for mr in project.masks.values_mut() {
        mr.path = rebase(&mr.path, from_dir, to_dir);
    }
    if let Some(sc) = project.seam_constraints.as_mut() {
        sc.layer.path = rebase(&sc.layer.path, from_dir, to_dir);
    }
    let ocio = project.color_management.ocio_config.take();
    if let Some(ocio) = ocio {
        project.color_management.ocio_config = Some(
            rebase(&PathBuf::from(&ocio), from_dir, to_dir)
                .to_string_lossy()
                .into_owned(),
        );
    }
    for patch in &mut project.patches {
        if let panobella_core::patch::PatchSource::ExternalLayer {
            rgb_path,
            alpha_path,
            ..
        } = &mut patch.source
        {
            *rgb_path = rebase(rgb_path, from_dir, to_dir);
            if let Some(a) = alpha_path.as_mut() {
                *a = rebase(a, from_dir, to_dir);
            }
        }
    }
}

/// Lexical relative-path diff (the CLI's implementation, moved here so the
/// SDK shares one behavior).
fn diff_paths(path: &std::path::Path, base: &std::path::Path) -> Option<PathBuf> {
    use std::path::Component;

    if path.is_absolute() != base.is_absolute() {
        return None;
    }

    let path_c: Vec<Component<'_>> = path.components().collect();
    let base_c: Vec<Component<'_>> = base.components().collect();

    if path.is_absolute() {
        let head_a: Vec<Component<'_>> = path_c
            .iter()
            .copied()
            .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
            .collect();
        let head_b: Vec<Component<'_>> = base_c
            .iter()
            .copied()
            .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
            .collect();
        if head_a != head_b {
            return None;
        }
    }

    let mut common = 0usize;
    while common < path_c.len() && common < base_c.len() && path_c[common] == base_c[common] {
        common += 1;
    }

    let mut out = PathBuf::new();
    for _ in common..base_c.len() {
        out.push("..");
    }
    for c in &path_c[common..] {
        out.push(c.as_os_str());
    }
    Some(out)
}
