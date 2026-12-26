use std::path::Path;

pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    aurastitch_project::project_fs::write_file_atomic(path, bytes, true)
}
