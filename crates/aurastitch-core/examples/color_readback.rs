use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let Some(p) = args.next() else {
        anyhow::bail!("usage: color_readback <path>");
    };
    let path = PathBuf::from(p);
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut out = serde_json::Map::new();
    out.insert(
        "path".to_string(),
        serde_json::Value::String(path.display().to_string()),
    );
    out.insert("ext".to_string(), serde_json::Value::String(ext.clone()));

    match ext.as_str() {
        "png" => {
            let bytes = std::fs::read(&path)?;
            if let Some((_name, icc)) =
                aurastitch_core::export::color_profile::png_extract_iccp(&bytes)?
            {
                out.insert(
                    "icc_bytes".to_string(),
                    serde_json::Value::Number(icc.len().into()),
                );
                out.insert(
                    "icc_sha256".to_string(),
                    serde_json::Value::String(sha256_hex(&icc)),
                );
            }
        }
        "jpg" | "jpeg" => {
            let bytes = std::fs::read(&path)?;
            if let Some(icc) = aurastitch_core::export::color_profile::jpeg_extract_icc(&bytes)? {
                out.insert(
                    "icc_bytes".to_string(),
                    serde_json::Value::Number(icc.len().into()),
                );
                out.insert(
                    "icc_sha256".to_string(),
                    serde_json::Value::String(sha256_hex(&icc)),
                );
            }
        }
        "tif" | "tiff" | "dng" => {
            if let Some(icc) = aurastitch_core::export::color_profile::tiff_extract_icc(&path)? {
                out.insert(
                    "icc_bytes".to_string(),
                    serde_json::Value::Number(icc.len().into()),
                );
                out.insert(
                    "icc_sha256".to_string(),
                    serde_json::Value::String(sha256_hex(&icc)),
                );
            }
        }
        "exr" => {
            let meta = aurastitch_core::export::formats::exr::validate_exr_header(&path, 1, 1)
                .or_else(|_| {
                    // Size unknown; fall back to metadata-only read.
                    exr::meta::MetaData::read_from_file(&path, true).map_err(|e| anyhow::anyhow!(e))
                })?;
            if let Some(ch) = meta.headers[0].shared_attributes.chromaticities {
                out.insert(
                    "chromaticities".to_string(),
                    serde_json::json!({
                        "red": [ch.red.x(), ch.red.y()],
                        "green": [ch.green.x(), ch.green.y()],
                        "blue": [ch.blue.x(), ch.blue.y()],
                        "white": [ch.white.x(), ch.white.y()],
                    }),
                );
            }
            let mut icc_path = path.clone();
            icc_path.set_extension("icc");
            if icc_path.is_file() {
                let icc = std::fs::read(&icc_path)?;
                out.insert(
                    "icc_sidecar".to_string(),
                    serde_json::Value::String(icc_path.display().to_string()),
                );
                out.insert(
                    "icc_bytes".to_string(),
                    serde_json::Value::Number(icc.len().into()),
                );
                out.insert(
                    "icc_sha256".to_string(),
                    serde_json::Value::String(sha256_hex(&icc)),
                );
            }
        }
        _ => {}
    }

    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}
