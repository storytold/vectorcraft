//! Tests that need a process of their own.
//!
//! The crates below this one have this file as a module of their test program (`#[path]`), so that their tests build
//! without the crates that the rest of the test kit uses.

/// Runs the test `name` (its path in the test program, such as `system_fonts::a_test`) in a process without other
/// tests, for a test that changes state of the whole process, such as the Color Settings or the font database, or
/// needs it as it is when a program starts. Where the process has this test alone, it returns `true`, and the test
/// goes on. Elsewhere it starts the test again in a child process, waits for it, fails when the child's test fails,
/// prints what the child wrote to its standard error, and returns `false`: the test then returns.
pub fn in_own_process(name: &str) -> bool {
    const CHILD: &str = "VECTORCRAFT_TEST_OWN_PROCESS";
    // nextest gives each test a process, and names the test there.
    if is_process_of(name, std::env::var_os(CHILD), std::env::var_os("NEXTEST_TEST_NAME")) {
        return true;
    }
    let output =
        std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name, "--nocapture"]).env(CHILD, name).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
        "{name} failed in its own process:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    // A test that had nothing to check says so there.
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    false
}

/// Whether the process is that of the test `name` alone, where `child` is the test that [`in_own_process`] started it
/// for and `nextest` the one that nextest did. A child also has the variable of nextest from the test that started it.
pub(super) fn is_process_of(name: &str, child: Option<std::ffi::OsString>, nextest: Option<std::ffi::OsString>) -> bool {
    child.or(nextest).is_some_and(|test| test == name)
}
