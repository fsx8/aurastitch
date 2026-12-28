use proptest::prelude::*;

proptest! {
    #[test]
    fn project_loader_handles_arbitrary_json_without_panicking(input in "[ -~\\n\\r\\t]{0,4096}") {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("candidate.panobella");
        std::fs::write(&path, input.as_bytes()).expect("write candidate");
        let _ = panobella_project::PanobellaProjectV1::load_json(&path);
    }
}
