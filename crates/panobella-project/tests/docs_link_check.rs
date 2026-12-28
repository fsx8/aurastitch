use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_files_recursive(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn strip_anchor(s: &str) -> &str {
    match s.split_once('#') {
        Some((a, _)) => a,
        None => s,
    }
}

fn is_external_link(target: &str) -> bool {
    let t = target.trim();
    t.starts_with("http://")
        || t.starts_with("https://")
        || t.starts_with("mailto:")
        || t.starts_with('#')
}

fn check_link(from_file: &Path, target: &str, errors: &mut Vec<String>) {
    let raw = target.trim();
    if raw.is_empty() || is_external_link(raw) {
        return;
    }
    let raw = strip_anchor(raw);
    if raw.is_empty() {
        return;
    }

    // Resolve relative to the current file.
    let base = from_file.parent().unwrap_or_else(|| Path::new("."));
    let resolved = if raw.starts_with('/') {
        repo_root().join(raw.trim_start_matches('/'))
    } else {
        base.join(raw)
    };

    if !resolved.exists() {
        errors.push(format!(
            "broken link: {} -> {} (resolved to {})",
            from_file.display(),
            target,
            resolved.display()
        ));
    }
}

fn scan_markdown_links(md: &str, from_file: &Path, errors: &mut Vec<String>) {
    let mut in_code = false;
    for line in md.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }

        // Inline: [text](target)
        let mut rest = line;
        while let Some(idx) = rest.find("](") {
            let after = &rest[idx + 2..];
            let Some(end) = after.find(')') else {
                break;
            };
            let target = &after[..end];
            check_link(from_file, target, errors);
            rest = &after[end + 1..];
        }

        // Reference-style: [id]: target
        let t = line.trim();
        if t.starts_with('[') {
            if let Some(pos) = t.find("]:") {
                let rhs = t[pos + 2..].trim_start_matches(':').trim();
                let target = rhs.split_whitespace().next().unwrap_or("");
                check_link(from_file, target, errors);
            }
        }
    }
}

#[test]
fn cookbook_docs_have_valid_internal_links_and_version_tags() {
    let root = repo_root();
    let cookbook = root.join("docs/cookbook");
    assert!(cookbook.is_dir(), "missing {}", cookbook.display());

    let mut files = Vec::new();
    collect_files_recursive(&cookbook, &mut files);
    files.sort();

    let md_files: Vec<PathBuf> = files
        .into_iter()
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("md"))
        .collect();
    assert!(!md_files.is_empty());

    let mut errors = Vec::new();
    for p in &md_files {
        let bytes = std::fs::read(p).unwrap();
        let s = String::from_utf8_lossy(&bytes);
        if !s.contains("App version: 0.1.0") {
            errors.push(format!(
                "missing app version tag in {} (expected 'App version: 0.1.0')",
                p.display()
            ));
        }
        scan_markdown_links(&s, p, &mut errors);
    }

    if !errors.is_empty() {
        panic!("docs check failed:\n{}", errors.join("\n"));
    }
}
