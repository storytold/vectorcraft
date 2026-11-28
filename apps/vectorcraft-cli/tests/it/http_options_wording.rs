//! Regression coverage for experimental local HTTP options and diagnostics.
use std::process::Command;

#[test]
fn http_help_keeps_original_option_wording() {
    let output = Command::new(crate::bin()).args(["mcp", "--help"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let help = String::from_utf8(output.stdout).unwrap();
    const ORIGINAL: &str = "Experimental local HTTP:\n  vectorcraft-cli mcp --http 127.0.0.1:33981 --http-token-file PATH --connect 127.0.0.1:33982\n  Requires a private 64-hex-character bearer token file. No public binding or headless fallback.";
    assert!(help.contains(ORIGINAL), "original HTTP CLI help was changed:\n{help}");
}

#[test]
fn http_option_errors_keep_original_diagnostics() {
    for (args, message) in [
        (vec!["mcp", "--http"], "--http needs a loopback address"),
        (vec!["mcp", "--http-token-file"], "--http-token-file needs a path"),
        (vec!["mcp", "--http", "127.0.0.1:33981"], "--http requires --http-token-file"),
        (vec!["mcp", "--http-token-file", "unused"], "--http-token-file requires --http"),
    ] {
        let result = Command::new(crate::bin()).args(&args).output().unwrap();
        assert!(!result.status.success(), "{args:?} unexpectedly succeeded");
        let err = String::from_utf8_lossy(&result.stderr);
        assert!(err.contains(message), "{args:?} changed expected diagnostic ({message}): {err}");
    }
}

/// HTTP requires explicit read and write roots before starting a listener.
#[test]
fn http_refuses_missing_automation_roots() {
    let dir = vectorcraft_testkit::temp_dir("http-root-options");
    let path = dir.to_str().unwrap();
    for options in [vec![], vec!["--automation-read-root", path], vec!["--automation-write-root", path]] {
        let result = Command::new(crate::bin()).args(["mcp", "--http", "127.0.0.1:0", "--http-token-file", "unused"]).args(options).output().unwrap();
        assert!(!result.status.success());
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains("requires both --automation-read-root and --automation-write-root"), "{stderr}");
    }
    std::fs::remove_dir(dir).unwrap();
}
