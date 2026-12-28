//! Test photos that are downloaded instead of committed.
//!
//! A dataset whose photos belong to someone else lists them in `photos.json`:
//! where each one comes from, its size and its SHA-256, plus the author and
//! licence. The `fetch-photos` binary downloads them next to that file, where
//! git ignores them.

use std::path::Path;

pub const PHOTO_LIST: &str = "photos.json";

#[derive(Debug, Clone, serde::Deserialize)]
pub struct PhotoList {
    pub version: u32,
    pub title: String,
    pub author: String,
    pub license: String,
    pub license_url: String,
    pub photos: Vec<Photo>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct Photo {
    /// File name inside the dataset directory.
    pub file: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
    /// Page that documents author and licence.
    pub source: String,
}

impl PhotoList {
    /// The list of a dataset directory, or `None` when its images are
    /// committed.
    pub fn load(dataset_dir: &Path) -> anyhow::Result<Option<PhotoList>> {
        let path = dataset_dir.join(PHOTO_LIST);
        if !path.is_file() {
            return Ok(None);
        }
        let list: PhotoList = serde_json::from_slice(&std::fs::read(&path)?)
            .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        anyhow::ensure!(
            list.version == 1,
            "{}: unsupported version {}",
            path.display(),
            list.version
        );
        for photo in &list.photos {
            let plain = Path::new(&photo.file).file_name() == Some(photo.file.as_ref());
            anyhow::ensure!(
                plain && photo.url.starts_with("https://"),
                "{}: bad entry {}",
                path.display(),
                photo.file
            );
        }
        Ok(Some(list))
    }
}
