//! Embedded-metadata inspection and fix commands (GPS, heading/pitch/roll)
//! over user-picked JPEG/TIFF files, with backup + verify semantics.

use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::ipc;
use crate::services::fs::canonical_existing_local_file;

#[derive(Debug, Serialize)]
pub(crate) struct MetadataFixGpsResponse {
    lat_deg: f64,
    lon_deg: f64,
    alt_m: Option<f64>,
}

#[derive(Debug, Serialize)]
pub(crate) struct MetadataFixSummaryResponse {
    pub(crate) format: String,
    pub(crate) image_width: Option<u32>,
    pub(crate) image_height: Option<u32>,
    pub(crate) photosphere_equirect: bool,
    pub(crate) gps: Option<MetadataFixGpsResponse>,
    pub(crate) heading_deg: Option<f64>,
    pub(crate) pitch_deg: Option<f64>,
    pub(crate) roll_deg: Option<f64>,
}

#[derive(Debug, Serialize)]
pub(crate) struct MetadataFixPreviewResponse {
    current: MetadataFixSummaryResponse,
    target: MetadataFixSummaryResponse,
    backup_path: String,
}

fn normalize_heading_deg(value: f64) -> Result<f64, String> {
    if !value.is_finite() {
        return Err("heading must be finite".to_string());
    }
    Ok(value.rem_euclid(360.0))
}

fn validate_finite_angle(label: &str, value: f64) -> Result<f64, String> {
    if !value.is_finite() {
        return Err(format!("{label} must be finite"));
    }
    Ok(value)
}

fn validate_metadata_fix_gps(lat: f64, lon: f64, alt: Option<f64>) -> Result<(), String> {
    if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
        return Err("latitude must be finite and within [-90, 90]".to_string());
    }
    if !lon.is_finite() || !(-180.0..=180.0).contains(&lon) {
        return Err("longitude must be finite and within [-180, 180]".to_string());
    }
    if let Some(alt) = alt {
        if !alt.is_finite() {
            return Err("altitude must be finite".to_string());
        }
    }
    Ok(())
}

fn metadata_fix_backup_path(path: &Path) -> PathBuf {
    aurastitch_core::export::metadata::next_backup_path(path)
}

fn metadata_fix_build_target(
    current: &aurastitch_core::export::metadata::EmbeddedMetadata,
    lat_deg: Option<f64>,
    lon_deg: Option<f64>,
    alt_m: Option<f64>,
    heading_deg: Option<f64>,
    pitch_deg: Option<f64>,
    roll_deg: Option<f64>,
) -> Result<aurastitch_core::export::metadata::OutputMetadata, String> {
    let mut target = current.metadata.clone();
    if lat_deg.is_some() || lon_deg.is_some() || alt_m.is_some() {
        let lat =
            lat_deg.ok_or_else(|| "--lat-deg is required when setting GPS metadata".to_string())?;
        let lon =
            lon_deg.ok_or_else(|| "--lon-deg is required when setting GPS metadata".to_string())?;
        validate_metadata_fix_gps(lat, lon, alt_m)?;
        target.gps = Some(aurastitch_core::export::metadata::GpsMetadata {
            lat_deg: lat,
            lon_deg: lon,
            alt_m,
        });
    }
    if let Some(heading_deg) = heading_deg {
        target.heading_deg = Some(normalize_heading_deg(heading_deg)?);
    }
    if let Some(pitch_deg) = pitch_deg {
        target.pitch_deg = Some(validate_finite_angle("pitch", pitch_deg)?);
    }
    if let Some(roll_deg) = roll_deg {
        target.roll_deg = Some(validate_finite_angle("roll", roll_deg)?);
    }
    Ok(target)
}

pub(crate) fn metadata_fix_summary(
    meta: &aurastitch_core::export::metadata::EmbeddedMetadata,
    photosphere: bool,
) -> MetadataFixSummaryResponse {
    MetadataFixSummaryResponse {
        format: match meta.format {
            Some(aurastitch_core::export::metadata::EmbeddedMetadataFormat::Jpeg) => {
                "jpeg".to_string()
            }
            Some(aurastitch_core::export::metadata::EmbeddedMetadataFormat::Tiff) => {
                "tiff".to_string()
            }
            None => "unknown".to_string(),
        },
        image_width: meta.image_width,
        image_height: meta.image_height,
        photosphere_equirect: photosphere,
        gps: meta
            .metadata
            .gps
            .as_ref()
            .map(|gps| MetadataFixGpsResponse {
                lat_deg: gps.lat_deg,
                lon_deg: gps.lon_deg,
                alt_m: gps.alt_m,
            }),
        heading_deg: meta.metadata.heading_deg,
        pitch_deg: meta.metadata.pitch_deg,
        roll_deg: meta.metadata.roll_deg,
    }
}

fn metadata_fix_preview_impl(
    path: &Path,
    lat_deg: Option<f64>,
    lon_deg: Option<f64>,
    alt_m: Option<f64>,
    heading_deg: Option<f64>,
    pitch_deg: Option<f64>,
    roll_deg: Option<f64>,
) -> Result<MetadataFixPreviewResponse, String> {
    if !path.is_file() {
        return Err(format!("file not found: {}", path.display()));
    }
    let current = aurastitch_core::export::metadata::read_embedded_metadata(path)
        .map_err(|e| e.to_string())?;
    let target_meta = metadata_fix_build_target(
        &current,
        lat_deg,
        lon_deg,
        alt_m,
        heading_deg,
        pitch_deg,
        roll_deg,
    )?;
    let target = aurastitch_core::export::metadata::EmbeddedMetadata {
        format: current.format,
        image_width: current.image_width,
        image_height: current.image_height,
        metadata: target_meta,
        gpano: current.gpano.clone(),
    };
    Ok(MetadataFixPreviewResponse {
        current: metadata_fix_summary(&current, current.photosphere_equirect()),
        target: metadata_fix_summary(&target, true),
        backup_path: metadata_fix_backup_path(path).display().to_string(),
    })
}

fn validate_metadata_fix_container_path(path: &Path) -> Result<(), String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "jpg" | "jpeg" | "tif" | "tiff") {
        return Err(format!(
            "metadata fix supports only jpg, jpeg, tif, or tiff files: {}",
            path.display()
        ));
    }
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) async fn metadata_fix_preview(
    window: tauri::Window,
    path: String,
    lat_deg: Option<f64>,
    lon_deg: Option<f64>,
    alt_m: Option<f64>,
    heading_deg: Option<f64>,
    pitch_deg: Option<f64>,
    roll_deg: Option<f64>,
) -> Result<MetadataFixPreviewResponse, String> {
    ipc::authorize_in_window(
        "metadata_fix_preview",
        ipc::CommandCapability::MetadataWrite,
        window.label(),
    )?;
    let path = canonical_existing_local_file(&path)?;
    validate_metadata_fix_container_path(&path)?;
    // The embedded-metadata read can decode a large container — run on
    // spawn_blocking instead of a Tokio worker.
    tauri::async_runtime::spawn_blocking(move || {
        metadata_fix_preview_impl(
            &path,
            lat_deg,
            lon_deg,
            alt_m,
            heading_deg,
            pitch_deg,
            roll_deg,
        )
    })
    .await
    .map_err(|e| format!("metadata fix preview task failed: {e}"))?
}

#[tauri::command(rename_all = "snake_case")]
// Tauri command contract (snake_case IPC args)
#[allow(clippy::too_many_arguments)]
pub(crate) async fn metadata_fix_apply(
    window: tauri::Window,
    path: String,
    lat_deg: Option<f64>,
    lon_deg: Option<f64>,
    alt_m: Option<f64>,
    heading_deg: Option<f64>,
    pitch_deg: Option<f64>,
    roll_deg: Option<f64>,
) -> Result<MetadataFixPreviewResponse, String> {
    ipc::authorize_in_window(
        "metadata_fix_apply",
        ipc::CommandCapability::MetadataWrite,
        window.label(),
    )?;
    // The apply path rewrites file metadata (up to the 512 MB cap) —
    // long file I/O on spawn_blocking.
    tauri::async_runtime::spawn_blocking(move || {
        metadata_fix_apply_inner(
            path,
            lat_deg,
            lon_deg,
            alt_m,
            heading_deg,
            pitch_deg,
            roll_deg,
        )
    })
    .await
    .map_err(|e| format!("metadata fix apply task failed: {e}"))?
}

fn metadata_fix_apply_inner(
    path: String,
    lat_deg: Option<f64>,
    lon_deg: Option<f64>,
    alt_m: Option<f64>,
    heading_deg: Option<f64>,
    pitch_deg: Option<f64>,
    roll_deg: Option<f64>,
) -> Result<MetadataFixPreviewResponse, String> {
    const MAX_METADATA_FIX_BYTES: u64 = 512 * 1024 * 1024;
    let path = canonical_existing_local_file(&path)?;
    validate_metadata_fix_container_path(&path)?;
    let meta = std::fs::metadata(&path).map_err(|e| format!("stat {}: {e}", path.display()))?;
    if !meta.is_file() || meta.len() > MAX_METADATA_FIX_BYTES {
        return Err(format!(
            "metadata target is not an allowed regular file or is too large ({} bytes > max {}): {}",
            meta.len(),
            MAX_METADATA_FIX_BYTES,
            path.display()
        ));
    }
    let preview = metadata_fix_preview_impl(
        &path,
        lat_deg,
        lon_deg,
        alt_m,
        heading_deg,
        pitch_deg,
        roll_deg,
    )?;
    let backup_path = metadata_fix_backup_path(&path);
    std::fs::copy(&path, &backup_path).map_err(|e| e.to_string())?;
    let updated = aurastitch_core::export::metadata::write_embedded_metadata(
        &path,
        &aurastitch_core::export::metadata::OutputMetadata {
            gps: preview.target.gps.as_ref().map(|gps| {
                aurastitch_core::export::metadata::GpsMetadata {
                    lat_deg: gps.lat_deg,
                    lon_deg: gps.lon_deg,
                    alt_m: gps.alt_m,
                }
            }),
            heading_deg: preview.target.heading_deg,
            pitch_deg: preview.target.pitch_deg,
            roll_deg: preview.target.roll_deg,
        },
        true,
    )
    .map_err(|e| e.to_string())?;
    aurastitch_core::export::metadata::verify_expected_metadata_subset(
        &updated,
        &aurastitch_core::export::metadata::OutputMetadata {
            gps: preview.target.gps.as_ref().map(|gps| {
                aurastitch_core::export::metadata::GpsMetadata {
                    lat_deg: gps.lat_deg,
                    lon_deg: gps.lon_deg,
                    alt_m: gps.alt_m,
                }
            }),
            heading_deg: preview.target.heading_deg,
            pitch_deg: preview.target.pitch_deg,
            roll_deg: preview.target.roll_deg,
        },
        true,
    )
    .map_err(|e| e.to_string())?;
    let mut response = metadata_fix_preview_impl(&path, None, None, None, None, None, None)?;
    response.backup_path = backup_path.display().to_string();
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_fix_apply_rejects_unsupported_paths_before_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, b"not an image").unwrap();
        let err = metadata_fix_apply_inner(
            path.display().to_string(),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap_err();
        assert!(err.contains("metadata fix supports only"), "err={err}");
        assert!(!metadata_fix_backup_path(&path).exists());
    }
}
