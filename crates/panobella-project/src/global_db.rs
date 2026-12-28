use std::path::{Path, PathBuf};

use anyhow::Context as _;

fn project_dirs() -> anyhow::Result<directories_next::ProjectDirs> {
    directories_next::ProjectDirs::from("com", "panobella", "Panobella")
        .context("resolve user config directory")
}

/// What moves over from the settings folder of the old name.
const ADOPTED_CONFIG_FILES: [&str; 3] = ["settings.json", "lens_db.json", "camera_sensor_db.json"];

fn copy_legacy_config(old: &Path, new: &Path) -> anyhow::Result<()> {
    if new.exists() || !old.is_dir() {
        return Ok(());
    }
    // Copied aside and renamed, so a copy that fails is tried again.
    let mut staging = new.as_os_str().to_owned();
    staging.push(format!(".adopting-{}", std::process::id()));
    let staging = PathBuf::from(staging);
    let copy = || -> anyhow::Result<()> {
        std::fs::create_dir_all(&staging)
            .with_context(|| format!("create {}", staging.display()))?;
        for name in ADOPTED_CONFIG_FILES {
            let from = old.join(name);
            if from.is_file() {
                std::fs::copy(&from, staging.join(name))
                    .with_context(|| format!("copy {}", from.display()))?;
            }
        }
        std::fs::rename(&staging, new).with_context(|| format!("create {}", new.display()))
    };
    match copy() {
        // Another thread or program was quicker.
        Err(_) if new.exists() => Ok(()),
        result => result,
    }
}

/// The settings folder. The first program to ask for it under the new name
/// copies the preferences and the two databases from the old name's folder,
/// which stays as it is (ADR-0066). Asking before anything creates the folder is
/// what keeps that copy from being skipped.
pub fn default_user_config_dir() -> anyhow::Result<PathBuf> {
    if let Ok(path) = std::env::var("PANOBELLA_CONFIG_DIR") {
        return Ok(PathBuf::from(path));
    }
    let dir = project_dirs()?.config_dir().to_path_buf();
    if let Some(legacy) = directories_next::ProjectDirs::from("dev", "aurastitch", "AuraStitch") {
        copy_legacy_config(legacy.config_dir(), &dir)?;
    }
    Ok(dir)
}

pub fn default_camera_sensor_db_path() -> anyhow::Result<PathBuf> {
    if let Ok(path) = std::env::var("PANOBELLA_CAMERA_SENSOR_DB") {
        return Ok(PathBuf::from(path));
    }
    Ok(default_user_config_dir()?.join("camera_sensor_db.json"))
}

pub fn default_lens_db_path() -> anyhow::Result<PathBuf> {
    if let Ok(path) = std::env::var("PANOBELLA_LENS_DB") {
        return Ok(PathBuf::from(path));
    }
    Ok(default_user_config_dir()?.join("lens_db.json"))
}

pub fn ensure_parent_dir(path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_settings_are_copied_once_and_stay_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("dev.aurastitch.AuraStitch");
        let new = tmp.path().join("com.panobella.Panobella");
        copy_legacy_config(&old, &new).unwrap();
        assert!(!new.exists(), "nothing to copy creates nothing");

        std::fs::create_dir(&old).unwrap();
        for name in ADOPTED_CONFIG_FILES {
            std::fs::write(old.join(name), name).unwrap();
        }
        std::fs::write(old.join("session_runtime.json"), "stays").unwrap();
        copy_legacy_config(&old, &new).unwrap();
        for name in ADOPTED_CONFIG_FILES {
            assert_eq!(std::fs::read_to_string(new.join(name)).unwrap(), name);
            assert!(old.join(name).is_file(), "the old folder is left alone");
        }
        assert!(!new.join("session_runtime.json").exists());

        std::fs::write(old.join("settings.json"), "changed later").unwrap();
        copy_legacy_config(&old, &new).unwrap();
        assert_eq!(
            std::fs::read_to_string(new.join("settings.json")).unwrap(),
            "settings.json"
        );
    }
}
