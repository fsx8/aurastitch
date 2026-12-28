use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("need at least 2 input images")]
    NotEnoughInputs,

    #[error("failed to read file: {path}")]
    ReadFile {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("failed to decode image: {path}")]
    DecodeImage {
        path: PathBuf,
        source: image::ImageError,
    },

    #[error("failed to write file: {path}")]
    WriteFile {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("unsupported image format: {path}")]
    UnsupportedFormat { path: PathBuf },

    #[error("lens heuristics blocked run; pass --force to override")]
    LensHeuristicsBlocked { warnings: Vec<String> },

    #[error("invalid control points: {message}")]
    InvalidControlPoints { message: String },

    #[error("invalid HDR bracket: {message}")]
    InvalidHdrBracket { message: String },

    #[error("invalid lens config: {message}")]
    InvalidLensConfig { message: String },

    #[error("invalid RAW data in {path}: {message}")]
    InvalidRawData { path: PathBuf, message: String },

    #[error("invalid project file: {message}")]
    InvalidProjectFile { message: String },

    #[error("missing data: {message}")]
    MissingData { message: String },

    #[error("cancelled")]
    Cancelled,

    #[error("render stopped early at caller request")]
    StoppedEarly,
}
