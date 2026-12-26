//! Downloads the test photos that are not committed (see `photos.json` in
//! `datasets/real-*`). Photos already present and intact are kept, so running
//! it again only fetches what is missing.
//!
//! ```text
//! cargo run -p aurastitch-tests --release --bin fetch-photos            # all sets
//! cargo run -p aurastitch-tests --release --bin fetch-photos -- real-library
//! ```
//!
//! Needs `curl`, which macOS, Windows and nearly every Linux ship.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Context;
use sha2::Digest;

#[path = "../photos.rs"]
mod photos;
use photos::{Photo, PhotoList};

fn main() -> anyhow::Result<()> {
    let wanted: Vec<String> = std::env::args().skip(1).collect();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("datasets");
    let mut names: Vec<String> = std::fs::read_dir(&root)?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| wanted.is_empty() || wanted.contains(name))
        .collect();
    names.sort();
    if let Some(unknown) = wanted.iter().find(|name| !names.contains(name)) {
        anyhow::bail!("no dataset {unknown}");
    }

    for name in names {
        let dir = root.join(&name);
        let Some(list) = PhotoList::load(&dir)? else {
            continue;
        };
        println!(
            "{name}: \"{}\" by {}, {} ({})",
            list.title, list.author, list.license, list.license_url
        );
        let mut fetched = 0;
        for photo in &list.photos {
            let target = dir.join(&photo.file);
            if target.is_file() && verify(&target, photo).is_ok() {
                continue;
            }
            fetch(&target, photo).with_context(|| format!("{name}/{}", photo.file))?;
            fetched += 1;
        }
        println!("{name}: {} photos, {fetched} downloaded", list.photos.len());
    }
    Ok(())
}

fn verify(path: &Path, photo: &Photo) -> anyhow::Result<()> {
    let data = std::fs::read(path)?;
    let sha256 = hex::encode(sha2::Sha256::digest(&data));
    anyhow::ensure!(
        data.len() as u64 == photo.bytes && sha256 == photo.sha256,
        "{} changed at its source ({} bytes, SHA-256 {sha256}); see {}",
        photo.url,
        data.len(),
        photo.source
    );
    Ok(())
}

/// Downloads to a temporary name and renames only a verified file, so an
/// interrupted run never leaves a broken photo behind.
fn fetch(target: &Path, photo: &Photo) -> anyhow::Result<()> {
    let partial = target.with_extension("part");
    // curl waits as long as the server asks for when it answers "too many
    // requests"; the pause between files keeps that from happening.
    let status = Command::new("curl")
        .args(["--fail", "--location", "--silent", "--show-error"])
        .args(["--retry", "5", "--retry-max-time", "1800"])
        .args(["--user-agent", "panorama-test-fetch/1.0", "--output"])
        .arg(&partial)
        .arg(&photo.url)
        .status()
        .context("run curl")?;
    let result = if status.success() {
        verify(&partial, photo)
    } else {
        Err(anyhow::anyhow!("curl failed for {}: {status}", photo.url))
    };
    if let Err(error) = result {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    std::fs::rename(&partial, target)?;
    std::thread::sleep(std::time::Duration::from_secs(1));
    Ok(())
}
