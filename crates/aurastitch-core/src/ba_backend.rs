/// Bundle-adjustment backend selection.
///
/// This is a technical runtime choice (not a roadmap concept).
/// Historical note: first introduced during the Phase D implementation work.
#[derive(Debug, Clone)]
pub enum BaBackend {
    /// Use the in-process BA solver (pure Rust).
    InProcess,
    /// Run BA in an external process over stdin/stdout JSON.
    ExternalProcess { cmd: Vec<String>, timeout_ms: u64 },
    /// Skip BA (use initial cameras as-is).
    Noop,
}
