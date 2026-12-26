//! Camera Database dialog commands.
//!
//! Persistence already exists in-tree: `aurastitch_project::CameraSensorDbV1`
//! is a versioned JSON store beside the settings file
//! (`default_camera_sensor_db_path()` → `<config>/camera_sensor_db.json`)
//! consumed by the EXIF/metadata auto-match paths. This module exposes the
//! three dialog commands over it (`camera_db_list` / `camera_db_add` /
//! `camera_db_remove`); the dialog shows exactly "Camera | Sensor
//! Diagonal" columns, so the sensor diagonal is carried in and split into the
//! store's `sensor_width_mm`/`sensor_height_mm` at the standard 3:2 aspect
//! (a diagonal-only entry is enough).

use serde::Serialize;

use crate::ipc;
use crate::services::project::load_global_camera_sensor_db;

fn camera_db_path() -> Result<std::path::PathBuf, String> {
    aurastitch_project::default_camera_sensor_db_path().map_err(|e| e.to_string())
}

fn save_camera_db(db: &aurastitch_project::CameraSensorDbV1) -> Result<(), String> {
    let path = camera_db_path()?;
    db.save_json(&path).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CameraDbListResponse {
    global_db_path: String,
    entries: Vec<CameraDbEntryResponse>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CameraDbEntryResponse {
    stable_id: String,
    make: String,
    model: String,
    /// `hypot(sensor_width_mm, sensor_height_mm)` — the single number the
    /// dialog shows.
    sensor_diagonal_mm: f64,
    /// Entry origin: "user" (the editable store) or "factory" (the bundled
    /// read-only factory entries surfaced by the merged view).
    origin: String,
    /// Public source reference for factory entries; `None` for user entries.
    source: Option<String>,
}

fn entry_response(entry: &aurastitch_project::CameraSensorDbEntryV1) -> CameraDbEntryResponse {
    let factory =
        aurastitch_project::factory_db::is_factory_provenance(entry.provenance.as_deref());
    let source = if factory {
        aurastitch_project::factory_db::factory_camera_facts()
            .get(&entry.stable_id)
            .map(|facts| facts.source.clone())
    } else {
        None
    };
    CameraDbEntryResponse {
        stable_id: entry.stable_id.clone(),
        make: entry.make.clone(),
        model: entry.model.clone(),
        sensor_diagonal_mm: (entry.sensor_width_mm * entry.sensor_width_mm
            + entry.sensor_height_mm * entry.sensor_height_mm)
            .sqrt(),
        origin: if factory { "factory" } else { "user" }.to_string(),
        source,
    }
}

/// List the user camera DB entries plus the bundled factory
/// entries (merged view; user entries override factory entries on identity
/// conflict — see `aurastitch_project::factory_db`). Factory rows are
/// read-only: `camera_db_remove` only ever touches the user store.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn camera_db_list() -> Result<CameraDbListResponse, String> {
    let db = load_global_camera_sensor_db()?;
    let merged = aurastitch_project::factory_db::merged_camera_db(&db);
    Ok(CameraDbListResponse {
        global_db_path: camera_db_path()?.display().to_string(),
        entries: merged.entries.iter().map(entry_response).collect(),
    })
}

/// "+": append an entry. `make`/`model`/`sensor_diagonal_mm`
/// are the dialog's inline-add fields; the diagonal is stored as the store's
/// width/height pair at the standard 3:2 sensor aspect. Validation and
/// stable-id allocation reuse the store's own rules.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn camera_db_add(
    window: tauri::Window,
    make: String,
    model: String,
    sensor_diagonal_mm: f64,
) -> Result<CameraDbListResponse, String> {
    ipc::authorize_in_window(
        "camera_db_add",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    if !sensor_diagonal_mm.is_finite() || sensor_diagonal_mm <= 0.0 {
        return Err("sensor_diagonal_mm must be finite and > 0".to_string());
    }
    // 3:2 aspect: w = d * 3/sqrt(13), h = d * 2/sqrt(13) (36/24 mm at d≈43.27).
    let width = sensor_diagonal_mm * 3.0 / 13f64.sqrt();
    let height = sensor_diagonal_mm * 2.0 / 13f64.sqrt();

    let make = make.trim().to_string();
    let model = model.trim().to_string();
    if make.is_empty() || model.is_empty() {
        return Err("camera make and model are required".to_string());
    }

    let mut db = load_global_camera_sensor_db()?;
    let base = format!(
        "{}:{}",
        make.to_lowercase().replace(' ', "-"),
        model.to_lowercase().replace(' ', "-")
    );
    let mut suffix = db.entries.len() + 1;
    let stable_id = loop {
        let candidate = if suffix == 1 {
            base.clone()
        } else {
            format!("{base}-{suffix}")
        };
        if db.entries.iter().any(|e| e.stable_id == candidate) {
            suffix += 1;
        } else {
            break candidate;
        }
    };
    db.entries.push(aurastitch_project::CameraSensorDbEntryV1 {
        stable_id,
        make,
        model,
        sensor_width_mm: width,
        sensor_height_mm: height,
        aliases: Vec::new(),
        provenance: None,
    });
    db.normalize_for_save();
    db.validate_basic().map_err(|e| e.to_string())?;
    save_camera_db(&db)?;
    let merged = aurastitch_project::factory_db::merged_camera_db(&db);
    Ok(CameraDbListResponse {
        global_db_path: camera_db_path()?.display().to_string(),
        entries: merged.entries.iter().map(entry_response).collect(),
    })
}

/// Trash: remove the selected entry.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn camera_db_remove(
    window: tauri::Window,
    stable_id: String,
) -> Result<CameraDbListResponse, String> {
    ipc::authorize_in_window(
        "camera_db_remove",
        ipc::CommandCapability::FilesystemExport,
        window.label(),
    )?;
    let mut db = load_global_camera_sensor_db()?;
    let before = db.entries.len();
    db.entries.retain(|entry| entry.stable_id != stable_id);
    if db.entries.len() == before {
        return Err(format!("camera DB entry not found: {stable_id}"));
    }
    db.validate_basic().map_err(|e| e.to_string())?;
    save_camera_db(&db)?;
    let merged = aurastitch_project::factory_db::merged_camera_db(&db);
    Ok(CameraDbListResponse {
        global_db_path: camera_db_path()?.display().to_string(),
        entries: merged.entries.iter().map(entry_response).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `21` dialog's sensor diagonal is `hypot(width, height)`: a stored
    /// 36×24 mm entry displays as ~43.27 mm, and `camera_db_add`'s 3:2 split
    /// inverts it exactly.
    #[test]
    fn sensor_diagonal_roundtrips_through_the_32_split() {
        let entry = aurastitch_project::CameraSensorDbEntryV1 {
            stable_id: "test:cam".to_string(),
            make: "test".to_string(),
            model: "cam".to_string(),
            sensor_width_mm: 36.0,
            sensor_height_mm: 24.0,
            aliases: Vec::new(),
            provenance: None,
        };
        let response = entry_response(&entry);
        assert!((response.sensor_diagonal_mm - 43.26661530556787).abs() < 1e-9);
        assert_eq!(response.origin, "user");

        let diagonal = response.sensor_diagonal_mm;
        let width = diagonal * 3.0 / 13f64.sqrt();
        let height = diagonal * 2.0 / 13f64.sqrt();
        assert!((width - 36.0).abs() < 1e-9);
        assert!((height - 24.0).abs() < 1e-9);
    }
}
