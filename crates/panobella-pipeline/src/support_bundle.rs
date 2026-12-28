use serde::{Deserialize, Serialize};

/// A deterministic manifest describing the contents of a support bundle zip.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SupportBundleManifestV1 {
    pub version: u32,
    pub created_at: String,
    pub app_version: String,
    pub redacted_paths: bool,
    pub entries: Vec<SupportBundleEntryV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SupportBundleEntryV1 {
    pub path: String,
    pub kind: String,
    pub bytes: u64,
}

impl SupportBundleManifestV1 {
    pub fn new(created_at: String, redacted_paths: bool) -> Self {
        Self {
            version: 1,
            created_at,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            redacted_paths,
            entries: Vec::new(),
        }
    }

    pub fn add_entry(&mut self, path: impl Into<String>, kind: impl Into<String>, bytes: u64) {
        let p = normalize_bundle_path(&path.into());
        self.entries.push(SupportBundleEntryV1 {
            path: p,
            kind: kind.into(),
            bytes,
        });
    }

    pub fn sort_entries(&mut self) {
        self.entries.sort_by(|a, b| a.path.cmp(&b.path));
    }
}

pub fn normalize_bundle_path(p: &str) -> String {
    // Normalize separators and strip leading "./".
    let mut s = p.replace('\\', "/");
    while s.starts_with("./") {
        s = s[2..].to_string();
    }
    // Prevent parent traversal in bundle paths.
    // If any component is "..", replace it with "_".
    let parts: Vec<&str> = s.split('/').collect();
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        if part == ".." {
            out.push("_");
        } else if part.is_empty() {
            // collapse repeated slashes
            continue;
        } else {
            out.push(part);
        }
    }
    let joined = out.join("/");
    if joined.is_empty() {
        "_".to_string()
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_bundle_path_is_stable() {
        assert_eq!(normalize_bundle_path("./a/b"), "a/b");
        assert_eq!(normalize_bundle_path("a\\b"), "a/b");
        assert_eq!(normalize_bundle_path("a//b"), "a/b");
        assert_eq!(normalize_bundle_path("../secrets.txt"), "_/secrets.txt");
        assert_eq!(normalize_bundle_path(""), "_");
    }

    #[test]
    fn manifest_entry_sorting_is_deterministic() {
        let mut m = SupportBundleManifestV1::new("2026-01-01T00:00:00Z".to_string(), false);
        m.add_entry("b.txt", "text", 2);
        m.add_entry("a.txt", "text", 1);
        m.sort_entries();
        assert_eq!(m.entries[0].path, "a.txt");
        assert_eq!(m.entries[1].path, "b.txt");
    }

    #[test]
    fn manifest_json_snapshot() {
        let mut m = SupportBundleManifestV1::new("2026-01-01T00:00:00Z".to_string(), true);
        m.add_entry("project.json", "project", 123);
        m.add_entry("logs/cli.txt", "logs", 10);
        m.sort_entries();
        let s = serde_json::to_string_pretty(&m).unwrap();
        let expected = format!(
            "{{\n  \"version\": 1,\n  \"created_at\": \"2026-01-01T00:00:00Z\",\n  \"app_version\": \"{}\",\n  \"redacted_paths\": true,\n  \"entries\": [\n    {{\n      \"path\": \"logs/cli.txt\",\n      \"kind\": \"logs\",\n      \"bytes\": 10\n    }},\n    {{\n      \"path\": \"project.json\",\n      \"kind\": \"project\",\n      \"bytes\": 123\n    }}\n  ]\n}}",
            env!("CARGO_PKG_VERSION")
        );
        assert_eq!(s, expected);
    }
}
