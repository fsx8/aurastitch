use std::{
    cell::RefCell,
    ffi::{c_char, CStr, CString},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use aurastitch_sdk::v1::{align::AlignOptions, project::Project, render::RenderConfig, Sdk};

#[repr(C)]
pub struct as_project_t {
    _private: [u8; 0],
}

/// Heap slot behind an `as_project_t` handle.
///
/// The slot is never freed: `as_project_free` only takes the project out of
/// it. A host that uses a handle after freeing it, or frees it twice, even
/// from several threads at once, therefore reads a valid empty slot and gets a
/// "not live" error. That costs a few dozen bytes per opened project until the
/// process ends, which is the price of keeping every pointer the ABI handed
/// out valid; the project itself is released.
struct ProjectHandle {
    /// An operation clones the `Arc` and works on that, so a free during the
    /// operation neither waits for it nor takes the project away from it.
    project: Mutex<Option<Arc<Project>>>,
}

impl ProjectHandle {
    fn leak(project: Project) -> *mut as_project_t {
        let handle = Box::new(Self {
            project: Mutex::new(Some(Arc::new(project))),
        });
        Box::into_raw(handle).cast()
    }

    /// Shared access only: other threads may hold the same handle.
    ///
    /// # Safety
    /// `p` must be null or a pointer returned by [`Self::leak`].
    unsafe fn slot<'a>(p: *const as_project_t) -> Option<MutexGuard<'a, Option<Arc<Project>>>> {
        let handle = unsafe { p.cast::<Self>().as_ref() }?;
        // The slot is whole even if a thread panicked while it held the lock.
        Some(
            handle
                .project
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct as_version_t {
    major: u32,
    minor: u32,
    patch: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(non_camel_case_types)]
pub enum as_status_t {
    AS_STATUS_OK = 0,
    AS_STATUS_INVALID_ARGUMENT = 1,
    AS_STATUS_IO = 2,
    AS_STATUS_JSON = 3,
    AS_STATUS_INTERNAL = 4,
    AS_STATUS_CANCELLED = 5,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct as_string_t {
    pub ptr: *mut c_char,
    pub len: usize,
}

thread_local! {
    static LAST_ERROR: RefCell<Option<CString>> = const { RefCell::new(None) };
}

fn set_last_error(msg: CString) {
    LAST_ERROR.with(|e| {
        *e.borrow_mut() = Some(msg);
    });
}

fn clear_last_error() {
    LAST_ERROR.with(|e| {
        *e.borrow_mut() = None;
    });
}

fn status_from_error(e: &anyhow::Error) -> as_status_t {
    for cause in e.chain() {
        if let Some(sdk) = cause.downcast_ref::<aurastitch_sdk::v1::Error>() {
            // The SDK error carries the taxonomy; map it mechanically.
            match sdk {
                aurastitch_sdk::v1::Error::InvalidArgument(_) => {
                    return as_status_t::AS_STATUS_INVALID_ARGUMENT;
                }
                aurastitch_sdk::v1::Error::Io(_) => return as_status_t::AS_STATUS_IO,
                aurastitch_sdk::v1::Error::Json(_) => return as_status_t::AS_STATUS_JSON,
                aurastitch_sdk::v1::Error::Cancelled => {
                    return as_status_t::AS_STATUS_CANCELLED;
                }
                aurastitch_sdk::v1::Error::Anyhow(_) => {
                    // Fall through and keep inspecting the chain.
                }
            }
        }
        if cause.is::<aurastitch_sdk::v1::Error>() {
            continue;
        }
        if cause.is::<std::io::Error>() {
            return as_status_t::AS_STATUS_IO;
        }
        if cause.is::<serde_json::Error>() {
            return as_status_t::AS_STATUS_JSON;
        }
        if cause.is::<aurastitch_core::Error>() || cause.is::<aurastitch_engine::EngineError>() {
            let cancelled = if let Some(ce) = cause.downcast_ref::<aurastitch_core::Error>() {
                matches!(ce, aurastitch_core::Error::Cancelled)
            } else if let Some(ee) = cause.downcast_ref::<aurastitch_engine::EngineError>() {
                matches!(ee, aurastitch_engine::EngineError::Cancelled { .. })
            } else {
                false
            };
            if cancelled {
                return as_status_t::AS_STATUS_CANCELLED;
            }
        }
        if cause.is::<std::str::Utf8Error>() {
            return as_status_t::AS_STATUS_INVALID_ARGUMENT;
        }
    }
    as_status_t::AS_STATUS_INTERNAL
}

/// Guard every entrypoint with `catch_unwind`: a Rust panic unwinding out of
/// an `extern "C"` function is undefined behavior (and aborts host processes
/// in practice). Converted here into a normal error return.
fn run_guarded<F, T>(f: F) -> anyhow::Result<T>
where
    F: FnOnce() -> anyhow::Result<T>,
{
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(payload) => {
            let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "unknown panic payload".to_string()
            };
            anyhow::bail!("internal panic (contained at C ABI boundary): {msg}")
        }
    }
}

unsafe fn cstr_to_pathbuf(s: *const c_char) -> anyhow::Result<PathBuf> {
    if s.is_null() {
        anyhow::bail!("null pointer");
    }
    let c = CStr::from_ptr(s);
    let st = c.to_str().map_err(|_| anyhow::anyhow!("non-utf8 string"))?;
    Ok(PathBuf::from(st))
}

unsafe fn write_string(out: *mut as_string_t, s: &str) -> as_status_t {
    if out.is_null() {
        set_last_error(CString::new("null out string").unwrap());
        return as_status_t::AS_STATUS_INVALID_ARGUMENT;
    }
    match CString::new(s) {
        Ok(cs) => {
            let len = cs.as_bytes().len();
            let ptr = cs.into_raw();
            (*out).ptr = ptr;
            (*out).len = len;
            as_status_t::AS_STATUS_OK
        }
        Err(_) => {
            set_last_error(CString::new("string contained interior NUL").unwrap());
            as_status_t::AS_STATUS_INTERNAL
        }
    }
}

#[no_mangle]
pub extern "C" fn as_abi_version() -> as_version_t {
    as_version_t {
        major: 1,
        minor: 0,
        patch: 0,
    }
}

///
/// # Safety
/// `out` must be null (ignored) or point to writable memory suitable for holding an `as_string_t`.
#[no_mangle]
pub unsafe extern "C" fn as_last_error_message(out: *mut as_string_t) -> as_status_t {
    // A null `out` is a host bug, but it must not CLOBBER the stored error it
    // was asked to return (write_string reports its own argument error via
    // set_last_error, which would overwrite the pending message).
    if out.is_null() {
        return as_status_t::AS_STATUS_INVALID_ARGUMENT;
    }
    let msg = LAST_ERROR.with(|e| e.borrow().clone());
    let Some(msg) = msg else {
        // No error; return empty string.
        unsafe {
            return write_string(out, "");
        }
    };
    let s = msg.to_string_lossy().to_string();
    let st = unsafe { write_string(out, &s) };
    if st == as_status_t::AS_STATUS_OK {
        clear_last_error();
    }
    st
}

///
/// # Safety
/// `s.ptr` must have been produced by this library (via `as_last_error_message`) and must not be freed more than once.
#[no_mangle]
pub unsafe extern "C" fn as_string_free(s: as_string_t) {
    if s.ptr.is_null() {
        return;
    }
    unsafe {
        let _ = CString::from_raw(s.ptr);
    }
}

/// # Safety
/// `p` must be null or a handle returned by this library, freed or not.
unsafe fn project_from_handle(p: *const as_project_t) -> anyhow::Result<Arc<Project>> {
    let Some(slot) = (unsafe { ProjectHandle::slot(p) }) else {
        anyhow::bail!("null project");
    };
    slot.clone().ok_or_else(|| {
        aurastitch_sdk::v1::Error::InvalidArgument(
            "project handle is not live (already freed or invalid)".to_string(),
        )
        .into()
    })
}

///
/// # Safety
/// `project_path` must be null or a valid NUL-terminated UTF-8 C string; `out_project` must be null or point to writable memory for an `as_project_t` handle.
#[no_mangle]
pub unsafe extern "C" fn as_project_open(
    project_path: *const c_char,
    out_project: *mut *mut as_project_t,
) -> as_status_t {
    clear_last_error();
    if out_project.is_null() {
        set_last_error(CString::new("null out_project").unwrap());
        return as_status_t::AS_STATUS_INVALID_ARGUMENT;
    }
    let result = run_guarded(|| -> anyhow::Result<*mut as_project_t> {
        let path = unsafe { cstr_to_pathbuf(project_path)? };
        let project = Project::open(&path)?;
        Ok(ProjectHandle::leak(project))
    });
    match result {
        Ok(ptrp) => {
            unsafe { *out_project = ptrp };
            as_status_t::AS_STATUS_OK
        }
        Err(e) => {
            set_last_error(
                CString::new(format!("{e:#}"))
                    .unwrap_or_else(|_| CString::new("error".to_string()).unwrap()),
            );
            status_from_error(&e)
        }
    }
}

///
/// # Safety
/// `project_path` and every entry of `image_paths` must be null or valid NUL-terminated UTF-8 C strings, `image_paths` must contain exactly `image_count` entries, and `out_project` must be null or point to writable memory for an `as_project_t` handle.
#[no_mangle]
pub unsafe extern "C" fn as_project_create_from_images(
    project_path: *const c_char,
    image_paths: *const *const c_char,
    image_count: usize,
    out_project: *mut *mut as_project_t,
) -> as_status_t {
    clear_last_error();
    if out_project.is_null() {
        set_last_error(CString::new("null out_project").unwrap());
        return as_status_t::AS_STATUS_INVALID_ARGUMENT;
    }
    let result = run_guarded(|| -> anyhow::Result<*mut as_project_t> {
        let project_path = unsafe { cstr_to_pathbuf(project_path)? };
        if image_paths.is_null() {
            anyhow::bail!("null image_paths");
        }
        let mut paths = Vec::with_capacity(image_count);
        for i in 0..image_count {
            let p = unsafe { *image_paths.add(i) };
            paths.push(unsafe { cstr_to_pathbuf(p)? });
        }
        let project = Project::create_from_images(&project_path, &paths)?;
        Ok(ProjectHandle::leak(project))
    });
    match result {
        Ok(ptrp) => {
            unsafe { *out_project = ptrp };
            as_status_t::AS_STATUS_OK
        }
        Err(e) => {
            set_last_error(
                CString::new(format!("{e:#}"))
                    .unwrap_or_else(|_| CString::new("error".to_string()).unwrap()),
            );
            status_from_error(&e)
        }
    }
}

///
/// # Safety
/// `project` must be null or a handle returned by `as_project_open` or `as_project_create_from_images`. Freeing it again does nothing.
#[no_mangle]
pub unsafe extern "C" fn as_project_free(project: *mut as_project_t) {
    let Some(project) = (unsafe { ProjectHandle::slot(project) }).and_then(|mut slot| slot.take())
    else {
        return;
    };
    // Dropped outside the lock; a panic must not cross into the host.
    let _ = run_guarded(|| {
        drop(project);
        Ok(())
    });
}

/// Explicitly clear the last error state.
///
/// `as_last_error_message` already clears on a successful read; this allows
/// hosts to reset the state without consuming it.
#[no_mangle]
pub extern "C" fn as_error_clear() {
    clear_last_error();
}

///
/// # Safety
/// `project` must be null or a handle returned by this library (a freed one is reported as an error); `cache_dir` must be null or a valid NUL-terminated UTF-8 C string; `out_alignment_json` must be null or point to writable memory for an `as_string_t`.
#[no_mangle]
pub unsafe extern "C" fn as_align(
    project: *const as_project_t,
    cache_dir: *const c_char,
    shared_cache: u8,
    out_alignment_json: *mut as_string_t,
) -> as_status_t {
    clear_last_error();
    let result = run_guarded(|| -> anyhow::Result<String> {
        let project = unsafe { project_from_handle(project)? };
        let cache_dir = unsafe { cstr_to_pathbuf(cache_dir)? };
        let sdk = Sdk::new(cache_dir).with_shared_cache(shared_cache != 0);
        let r = sdk.align(&project, AlignOptions::default())?;
        Ok(serde_json::to_string(&serde_json::json!({
            "cameras": r.cameras,
        }))?)
    });
    match result {
        Ok(json) => unsafe { write_string(out_alignment_json, &json) },
        Err(e) => {
            set_last_error(
                CString::new(format!("{e:#}"))
                    .unwrap_or_else(|_| CString::new("error".to_string()).unwrap()),
            );
            status_from_error(&e)
        }
    }
}

///
/// # Safety
/// `project` must be null or a handle returned by this library (a freed one is reported as an error); `out_dir` and `cache_dir` must be null or valid NUL-terminated UTF-8 C strings; `out_report_json` must be null or point to writable memory for an `as_string_t`.
#[no_mangle]
pub unsafe extern "C" fn as_render(
    project: *const as_project_t,
    out_dir: *const c_char,
    cache_dir: *const c_char,
    shared_cache: u8,
    out_report_json: *mut as_string_t,
) -> as_status_t {
    clear_last_error();
    let result = run_guarded(|| -> anyhow::Result<String> {
        let project = unsafe { project_from_handle(project)? };
        let out_dir = unsafe { cstr_to_pathbuf(out_dir)? };
        let cache_dir = unsafe { cstr_to_pathbuf(cache_dir)? };
        let sdk = Sdk::new(cache_dir).with_shared_cache(shared_cache != 0);
        let report = sdk.render(&project, RenderConfig::default().out_dir(out_dir))?;
        Ok(serde_json::to_string(&report)?)
    });
    match result {
        Ok(json) => unsafe { write_string(out_report_json, &json) },
        Err(e) => {
            set_last_error(
                CString::new(format!("{e:#}"))
                    .unwrap_or_else(|_| CString::new("error".to_string()).unwrap()),
            );
            status_from_error(&e)
        }
    }
}

///
/// # Safety
/// `out_dir`, `output_path`, `format`, and `project_json_path_or_null` must be null or valid NUL-terminated UTF-8 C strings; `out_sha256_hex` must be null or point to writable memory for an `as_string_t`.
#[no_mangle]
pub unsafe extern "C" fn as_export_from_tiles_rgb16(
    out_dir: *const c_char,
    output_path: *const c_char,
    format: *const c_char,
    project_json_path_or_null: *const c_char,
    out_sha256_hex: *mut as_string_t,
) -> as_status_t {
    clear_last_error();
    let result = run_guarded(|| -> anyhow::Result<String> {
        let out_dir = unsafe { cstr_to_pathbuf(out_dir)? };
        let output_path = unsafe { cstr_to_pathbuf(output_path)? };
        let format = unsafe {
            if format.is_null() {
                anyhow::bail!("null format");
            }
            CStr::from_ptr(format)
                .to_str()
                .map_err(|_| anyhow::anyhow!("non-utf8 string"))?
                .to_string()
        };
        let project_path = unsafe {
            if project_json_path_or_null.is_null() {
                None
            } else {
                Some(cstr_to_pathbuf(project_json_path_or_null)?)
            }
        };

        let project_for_xmp = if let Some(pp) = project_path.as_ref() {
            Some(aurastitch_project::AuraProjectV1::load_json(pp)?)
        } else {
            None
        };
        aurastitch_engine::export_from_engine_out_dir_tiles_rgb16(
            &out_dir,
            &output_path,
            format.as_str(),
            aurastitch_core::export::options::TiffOptions::default(),
            project_for_xmp.as_ref(),
        )
    });
    match result {
        Ok(sha) => unsafe { write_string(out_sha256_hex, &sha) },
        Err(e) => {
            set_last_error(
                CString::new(format!("{e:#}"))
                    .unwrap_or_else(|_| CString::new("error".to_string()).unwrap()),
            );
            status_from_error(&e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    #[test]
    fn abi_version_is_1() {
        let v = as_abi_version();
        assert_eq!(v.major, 1);
    }

    #[test]
    fn open_project_smoke() {
        let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("aurastitch-tests/datasets/rig-preview-2x2");
        let proj_path = fixture_dir.join("project.json");
        let c_path = CString::new(proj_path.to_string_lossy().as_bytes()).unwrap();
        let mut out: *mut as_project_t = ptr::null_mut();
        let st = unsafe { as_project_open(c_path.as_ptr(), &mut out as *mut *mut as_project_t) };
        assert_eq!(st, as_status_t::AS_STATUS_OK);
        assert!(!out.is_null());
        unsafe { as_project_free(out) };
    }

    #[test]
    fn freed_project_handle_fails_cleanly_and_last_error_clears_on_read() {
        let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("aurastitch-tests/datasets/rig-preview-2x2");
        let proj_path = fixture_dir.join("project.json");
        let c_path = CString::new(proj_path.to_string_lossy().as_bytes()).unwrap();
        let mut out: *mut as_project_t = ptr::null_mut();
        let st = unsafe { as_project_open(c_path.as_ptr(), &mut out as *mut *mut as_project_t) };
        assert_eq!(st, as_status_t::AS_STATUS_OK);
        unsafe { as_project_free(out) };

        // Using the freed handle must fail with a clean invalid-argument
        // status instead of undefined behavior.
        let cache = tempfile::tempdir().unwrap();
        let c_cache = CString::new(cache.path().to_string_lossy().as_bytes()).unwrap();
        let mut json_out = as_string_t {
            ptr: ptr::null_mut(),
            len: 0,
        };
        let st = unsafe { as_align(out, c_cache.as_ptr(), 0, &mut json_out as *mut as_string_t) };
        assert_eq!(st, as_status_t::AS_STATUS_INVALID_ARGUMENT);

        // The error message is stored; reading it consumes (clears) it.
        let mut err = as_string_t {
            ptr: ptr::null_mut(),
            len: 0,
        };
        let st = unsafe { as_last_error_message(&mut err as *mut as_string_t) };
        assert_eq!(st, as_status_t::AS_STATUS_OK);
        let msg = unsafe { CStr::from_ptr(err.ptr).to_string_lossy().into_owned() };
        unsafe { as_string_free(err) };
        assert!(msg.contains("not live"), "unexpected message: {msg}");

        let mut err2 = as_string_t {
            ptr: ptr::null_mut(),
            len: 0,
        };
        let st = unsafe { as_last_error_message(&mut err2 as *mut as_string_t) };
        assert_eq!(st, as_status_t::AS_STATUS_OK);
        let empty = unsafe { CStr::from_ptr(err2.ptr).to_string_lossy().into_owned() };
        unsafe { as_string_free(err2) };
        assert!(empty.is_empty(), "error must clear on read, got {empty:?}");

        // as_error_clear also resets the state explicitly.
        as_error_clear();
    }

    /// Threads use and free one handle at the same time, twice each. Every
    /// call must return, with success or a "not live" error.
    #[test]
    fn a_handle_can_be_used_and_freed_from_several_threads() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("aurastitch-tests/datasets/rig-preview-2x2/project.json");
        let c_path = CString::new(fixture.to_string_lossy().as_bytes()).unwrap();
        for _ in 0..50 {
            let mut handle: *mut as_project_t = ptr::null_mut();
            let status = unsafe { as_project_open(c_path.as_ptr(), &mut handle) };
            assert_eq!(status, as_status_t::AS_STATUS_OK);
            let weak = Arc::downgrade(&unsafe { project_from_handle(handle) }.unwrap());
            let address = handle as usize;
            let start = std::sync::Barrier::new(8);
            std::thread::scope(|scope| {
                for thread in 0..8 {
                    let start = &start;
                    scope.spawn(move || {
                        let handle = address as *mut as_project_t;
                        start.wait();
                        for _ in 0..2 {
                            if thread % 2 == 0 {
                                unsafe { as_project_free(handle) };
                            } else if let Ok(project) = unsafe { project_from_handle(handle) } {
                                assert!(!project.path().as_os_str().is_empty());
                            }
                        }
                    });
                }
            });
            assert!(unsafe { project_from_handle(handle) }.is_err());
            assert!(weak.upgrade().is_none(), "the project itself is released");
        }
    }
}
