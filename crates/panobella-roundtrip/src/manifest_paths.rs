//! File names from an export manifest. The folder may have been edited, moved
//! or received from someone else, so a name in it only ever leads to a file
//! of that same folder: reimport copies what it finds into the project.

use std::path::{Path, PathBuf};

use anyhow::Context as _;

/// Checks that `name` is a plain relative path without `..`, on any platform
/// (a backslash and a drive letter count as such everywhere).
pub(crate) fn check_relative(name: &str) -> anyhow::Result<()> {
    let drive = matches!(name.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    let inside = !name.starts_with(['/', '\\']) && name.split(['/', '\\']).all(|part| part != "..");
    anyhow::ensure!(
        !name.is_empty() && !drive && inside,
        "the manifest names a file outside the exported folder: {name:?}"
    );
    Ok(())
}

/// `name` inside `dir`. A link that leads out of the folder is an error; a
/// missing file is not, the caller reports it.
pub(crate) fn resolve_in(dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    check_relative(name)?;
    let path = dir.join(name);
    anyhow::ensure!(
        !path.exists() || is_inside(dir, &path)?,
        "the manifest names a file outside the exported folder: {name:?} is a link"
    );
    Ok(path)
}

/// Whether the existing `path` lies in `dir` once links are followed.
pub(crate) fn is_inside(dir: &Path, path: &Path) -> anyhow::Result<bool> {
    // The parent of a bare file name is the empty path.
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let real = |p: &Path| {
        p.canonicalize()
            .with_context(|| format!("resolve {}", p.display()))
    };
    Ok(real(path)?.starts_with(real(dir)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_in_the_folder() {
        for name in ["a.png", "sub/a.png", "./a.png", "a..b.png", "10:30.png"] {
            assert!(check_relative(name).is_ok(), "{name}");
        }
        for name in [
            "",
            "..",
            "../a.png",
            "sub/../../a.png",
            "..\\a.png",
            "/etc/hosts",
            "\\\\server\\share\\a.png",
            "C:\\a.png",
            "C:a.png",
        ] {
            assert!(check_relative(name).is_err(), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_folder_are_refused() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("layers");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(root.path().join("private.png"), b"x").unwrap();
        std::fs::write(dir.join("a.png"), b"x").unwrap();
        std::os::unix::fs::symlink("../private.png", dir.join("out.png")).unwrap();
        std::os::unix::fs::symlink("a.png", dir.join("in.png")).unwrap();
        assert!(resolve_in(&dir, "a.png").is_ok());
        assert!(resolve_in(&dir, "in.png").is_ok());
        assert!(resolve_in(&dir, "missing.png").is_ok());
        assert!(resolve_in(&dir, "out.png").is_err());
    }
}
