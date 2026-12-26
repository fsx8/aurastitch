use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use pyo3::prelude::*;

use aurastitch_sdk::v1::{align::AlignOptions, project::Project, render::RenderConfig, Sdk};

#[pyclass]
struct PyProject {
    inner: Project,
}

/// Cancel handle for a running/cancelled render.
///
/// Set `cancelled = True` from any thread to request cancellation at the next
/// tile boundary; the render then persists a resumable checkpoint and raises
/// a `Cancelled` error class.
#[pyclass]
struct PyCancelHandle {
    flag: Arc<AtomicBool>,
}

#[pymethods]
impl PyCancelHandle {
    #[new]
    fn new() -> Self {
        Self {
            flag: Arc::new(AtomicBool::new(false)),
        }
    }

    #[getter]
    fn cancelled(&self) -> bool {
        self.flag.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[setter]
    fn set_cancelled(&self, value: bool) {
        self.flag.store(value, std::sync::atomic::Ordering::Relaxed);
    }
}

#[pymethods]
impl PyProject {
    fn path(&self) -> String {
        self.inner.path().to_string_lossy().to_string()
    }

    #[pyo3(signature = (cache_dir, shared_cache=None))]
    fn align<'py>(
        &self,
        py: Python<'py>,
        cache_dir: String,
        shared_cache: Option<bool>,
    ) -> PyResult<String> {
        // Alignment can take minutes; release the GIL so other Python threads
        // (and KeyboardInterrupt) stay responsive while it runs.
        py.detach(|| {
            let sdk =
                Sdk::new(PathBuf::from(cache_dir)).with_shared_cache(shared_cache.unwrap_or(false));
            let r = sdk
                .align(&self.inner, AlignOptions::default())
                .map_err(to_py_err)?;
            Ok(serde_json::to_string(&serde_json::json!({"cameras": r.cameras})).unwrap())
        })
    }

    #[pyo3(signature = (out_dir, cache_dir, shared_cache=None, on_progress=None, cancel=None, tile_size=None, checkpoint_every_tiles=None, ba_backend=None))]
    // (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
    #[allow(clippy::too_many_arguments)]
    fn render<'py>(
        &self,
        py: Python<'py>,
        out_dir: String,
        cache_dir: String,
        shared_cache: Option<bool>,
        on_progress: Option<Py<PyAny>>,
        cancel: Option<&PyCancelHandle>,
        tile_size: Option<u32>,
        checkpoint_every_tiles: Option<u32>,
        ba_backend: Option<String>,
    ) -> PyResult<String> {
        // Renders can run for hours; release the GIL for the duration so other
        // Python threads (including one flipping the cancel handle) stay live.
        py.detach(|| {
            let sdk =
                Sdk::new(PathBuf::from(cache_dir)).with_shared_cache(shared_cache.unwrap_or(false));
            let mut cfg = RenderConfig::default().out_dir(out_dir);
            // Optional overrides so embedders can match a first-party CLI
            // invocation exactly (the parity test relies on this): defaults
            // stay the SDK's (tile 512, checkpoint 32, InProcess BA).
            if let Some(ts) = tile_size {
                cfg.tile_size = ts;
            }
            if let Some(cpt) = checkpoint_every_tiles {
                cfg.checkpoint_every_tiles = cpt;
            }
            if let Some(backend) = ba_backend {
                cfg.ba_backend = match backend.as_str() {
                    "in_process" | "inprocess" => aurastitch_core::ba_backend::BaBackend::InProcess,
                    "noop" => aurastitch_core::ba_backend::BaBackend::Noop,
                    other => {
                        return Err(pyo3::exceptions::PyValueError::new_err(format!(
                            "unknown ba_backend '{other}' (expected in_process or noop)"
                        )))
                    }
                };
            }
            if let Some(cb) = on_progress {
                let cb = std::sync::Mutex::new(cb);
                cfg = cfg.with_progress(move |event| {
                    // Called without the GIL held; acquire it to invoke the callback.
                    Python::attach(|py| {
                        let payload = pyo3::types::PyDict::new(py);
                        let _ = payload.set_item("stage", event.stage.clone());
                        let _ = payload.set_item("progress", event.progress);
                        if let Some(eta) = event.eta_ms {
                            let _ = payload.set_item("eta_ms", eta);
                        }
                        let _ = cb.lock().map(|f| f.call1(py, (payload,)));
                    });
                });
            }
            if let Some(handle) = cancel {
                cfg = cfg.with_cancel(handle.flag.clone());
            }
            let report = sdk.render(&self.inner, cfg).map_err(to_py_err)?;
            Ok(serde_json::to_string(&report).unwrap())
        })
    }
}

fn to_py_err(e: aurastitch_sdk::v1::Error) -> PyErr {
    let message = format!("{e:#}");
    match e {
        aurastitch_sdk::v1::Error::Cancelled => {
            pyo3::exceptions::PyKeyboardInterrupt::new_err(message)
        }
        _ => pyo3::exceptions::PyRuntimeError::new_err(message),
    }
}

#[pyfunction]
fn abi_version() -> (u32, u32, u32) {
    (1, 0, 0)
}

#[pyfunction]
fn open_project(project_path: String) -> PyResult<PyProject> {
    let p = Project::open(project_path).map_err(to_py_err)?;
    Ok(PyProject { inner: p })
}

#[pyfunction]
fn create_project_from_images(
    project_path: String,
    image_paths: Vec<String>,
) -> PyResult<PyProject> {
    let paths: Vec<PathBuf> = image_paths.into_iter().map(PathBuf::from).collect();
    let p = Project::create_from_images(project_path, &paths).map_err(to_py_err)?;
    Ok(PyProject { inner: p })
}

#[pyfunction]
#[pyo3(signature = (out_dir, output_path, format, project_json_path=None))]
fn export_from_tiles_rgb16(
    py: Python<'_>,
    out_dir: String,
    output_path: String,
    format: String,
    project_json_path: Option<String>,
) -> PyResult<String> {
    let project_for_xmp = if let Some(p) = project_json_path.as_deref() {
        Some(
            aurastitch_project::AuraProjectV1::load_json(std::path::Path::new(p))
                .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(format!("{e:#}")))?,
        )
    } else {
        None
    };

    // Tile-store export is a long blocking pass; release the GIL.
    py.detach(|| {
        let sha = aurastitch_engine::export_from_engine_out_dir_tiles_rgb16(
            std::path::Path::new(&out_dir),
            std::path::Path::new(&output_path),
            &format,
            aurastitch_core::export::options::TiffOptions::default(),
            project_for_xmp.as_ref(),
        )
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(format!("{e:#}")))?;
        Ok(sha)
    })
}

#[pymodule]
fn aurastitch_py(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(abi_version, m)?)?;
    m.add_function(wrap_pyfunction!(open_project, m)?)?;
    m.add_function(wrap_pyfunction!(create_project_from_images, m)?)?;
    m.add_function(wrap_pyfunction!(export_from_tiles_rgb16, m)?)?;
    m.add_class::<PyProject>()?;
    m.add_class::<PyCancelHandle>()?;
    Ok(())
}
