use std::path::{Path, PathBuf};

use anyhow::Context as _;

fn project_dirs() -> anyhow::Result<directories_next::ProjectDirs> {
    directories_next::ProjectDirs::from("dev", "aurastitch", "AuraStitch")
        .context("resolve user config directory")
}

pub fn default_user_config_dir() -> anyhow::Result<PathBuf> {
    if let Ok(path) = std::env::var("AURASTITCH_CONFIG_DIR") {
        return Ok(PathBuf::from(path));
    }
    Ok(project_dirs()?.config_dir().to_path_buf())
}

pub fn default_camera_sensor_db_path() -> anyhow::Result<PathBuf> {
    if let Ok(path) = std::env::var("AURASTITCH_CAMERA_SENSOR_DB") {
        return Ok(PathBuf::from(path));
    }
    Ok(default_user_config_dir()?.join("camera_sensor_db.json"))
}

pub fn default_lens_db_path() -> anyhow::Result<PathBuf> {
    if let Ok(path) = std::env::var("AURASTITCH_LENS_DB") {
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
