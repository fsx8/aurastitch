mod common;

#[test]
fn version_flag_prints_package_version() {
    let output = common::command(env!("CARGO_BIN_EXE_panobella-cli"))
        .arg("--version")
        .output()
        .expect("run panobella-cli --version");

    assert!(output.status.success(), "status: {}", output.status);
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let expected = format!("panobella-cli {}", env!("CARGO_PKG_VERSION"));
    assert_eq!(stdout.trim(), expected);
}

#[test]
fn help_names_binary_without_v4() {
    let output = common::command(env!("CARGO_BIN_EXE_panobella-cli"))
        .arg("--help")
        .output()
        .expect("run panobella-cli --help");

    assert!(output.status.success(), "status: {}", output.status);
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    assert!(
        stdout.contains("Usage: panobella-cli"),
        "expected binary name in usage, got:\n{stdout}"
    );
    assert!(
        !stdout.contains("v4"),
        "help header should not mention v4, got:\n{stdout}"
    );
}
