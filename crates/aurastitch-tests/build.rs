//! Sets the cfg `run_datasets` when `AURASTITCH_RUN_DATASETS=1`. Without it the
//! slow suites are `#[ignore]`d, so a test run lists them as ignored instead of
//! passing them unseen.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=AURASTITCH_RUN_DATASETS");
    println!("cargo::rustc-check-cfg=cfg(run_datasets)");
    let on = std::env::var("AURASTITCH_RUN_DATASETS")
        .is_ok_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
    if on {
        println!("cargo::rustc-cfg=run_datasets");
    }
}
