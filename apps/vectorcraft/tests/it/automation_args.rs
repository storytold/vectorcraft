use std::process::{Command, Stdio};

/// Invalid roots must exit before desktop initialization on every platform, including a CI
/// machine with no display. A regression must fail rather than hang with a window open.
fn rejects(args: &[&str], message: &str) {
    rejects_with_env(args, &[], message);
}

/// Runs the desktop binary without a display, so on Linux a regression exits with a display
/// error, which the exact stderr check rejects, instead of opening a window.
fn rejects_with_env(args: &[&str], env: &[(&str, &str)], message: &str) {
    // Exact stderr excludes unrelated startup warnings or display errors that could otherwise
    // make a malformed invocation fail for an unrelated reason.
    assert_eq!(refusal(args, env), format!("vectorcraft: {message}\n"), "{args:?}");
}

/// What the desktop binary writes to stderr when it exits instead of starting.
fn refusal(args: &[&str], env: &[(&str, &str)]) -> String {
    let child = Command::new(crate::bin())
        .args(args)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("VECTORCRAFT_CONTROL_PORT")
        .env_remove("VECTORCRAFT_AUTOMATION_READ_ROOT")
        .env_remove("VECTORCRAFT_AUTOMATION_WRITE_ROOT")
        .env("VECTORCRAFT_NO_PREFS", "1")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let out = crate::exit_output(child, &format!("{args:?}: the desktop started instead of exiting"));
    assert!(!out.status.success(), "{args:?}");
    assert!(out.stdout.is_empty(), "{args:?}: {:?}", out.stdout);
    String::from_utf8(out.stderr).unwrap()
}

/// A control port without a folder of each kind stops the app before it starts, and before it creates the token file.
/// The message names what is missing and has a whole command to copy.
#[test]
fn a_control_port_without_both_folders_fails_before_startup() {
    let dir = tempfile::tempdir().unwrap();
    let (folder, token) = (dir.path().to_str().unwrap(), dir.path().join("token"));
    let token_file = format!("--control-token-file={}", token.display());
    let (read, write) = (format!("--automation-read-root={folder}"), format!("--automation-write-root={folder}"));
    /// Arguments, environment, and what the message says is missing.
    type Case<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)], &'a str);
    let port: &[(&str, &str)] = &[("VECTORCRAFT_CONTROL_PORT", "7979")];
    let cases: [Case<'_>; _] = [
        (&["--control", "7979"], &[], "neither was given"),
        (&["--control", "7979", &read], &[], "--automation-write-root is missing"),
        (&["--control", "7979", &write], &[], "--automation-read-root is missing"),
        (&[], port, "neither was given"),
        (&["--control", "7979"], &[("VECTORCRAFT_AUTOMATION_READ_ROOT", folder)], "--automation-write-root is missing"),
    ];
    for (args, env, missing) in cases {
        let error = refusal(&[args, &[token_file.as_str()]].concat(), env);
        assert!(error.starts_with("vectorcraft: --control (or VECTORCRAFT_CONTROL_PORT) needs "), "{args:?}: {error}");
        assert!(error.contains(missing), "{args:?}: {error}");
        let example = error.lines().nth(2).unwrap_or_default();
        for part in [" --control 7979 ", "--automation-read-root", "--automation-write-root"] {
            assert!(example.contains(part), "{args:?}: {error}");
        }
        assert!(!token.exists(), "{args:?}");
    }
    let gone = dir.path().join("gone");
    let error = refusal(&["--control", "7979", &read, &format!("--automation-write-root={}", gone.display())], &[]);
    assert!(error.contains("cannot open the automation write root"), "{error}");
}

#[test]
fn missing_empty_or_option_operands_fail_before_startup() {
    for flag in ["--automation-read-root", "--automation-write-root"] {
        rejects(&["--control", "7979", flag], &format!("{flag} needs a folder"));
        rejects(&[flag], &format!("{flag} needs a folder"));
        rejects(&["--control", "7979", &format!("{flag}=")], &format!("{flag} needs a non-empty folder"));
        rejects(&[flag, ""], &format!("{flag} needs a non-empty folder"));
        for next in ["--version", "--control", "--automation-write-root", "-folder"] {
            rejects(&[flag, next], &format!("{flag} needs a folder; use {flag}=<dir> for a folder starting with '-'"));
        }
    }
}

/// #3546: a root flag may be given more than once, in either spelling; a bad later operand still
/// stops the app before it starts.
#[test]
fn repeated_roots_are_accepted_for_both_spellings() {
    for flag in ["--automation-read-root", "--automation-write-root"] {
        let out = Command::new(crate::bin()).args([flag, ".", format!("{flag}=.").as_str(), flag, "./", "--version"]).output().unwrap();
        assert!(out.status.success(), "{flag}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("vectorcraft {}\n", env!("CARGO_PKG_VERSION")));
        assert!(out.stderr.is_empty());
        rejects(&[flag, ".", flag, ""], &format!("{flag} needs a non-empty folder"));
        rejects(&[&format!("{flag}=."), flag], &format!("{flag} needs a folder"));
    }
}

#[test]
fn explicit_dash_folder_does_not_consume_version() {
    let out =
        Command::new(crate::bin()).args(["--automation-read-root=-folder", "--automation-write-root", "./-folder", "--version"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("vectorcraft {}\n", env!("CARGO_PKG_VERSION")));
    assert!(out.stderr.is_empty());
}

/// `--control` without a port no longer starts the app without a control server, and the
/// argument after it isn't reinterpreted (#1373). The port's wording and range are the framework's
/// (`control_port`; port 0 picks a free port).
#[test]
fn control_without_a_valid_port_fails_before_startup() {
    use craft::automation::args::OptionsError;
    let not_a_port = |value: &str, shown: &str| OptionsError::NotAPort { value: value.into(), shown: shown.into() }.to_string();
    let flag = "--control <PORT>";
    rejects(&["--control", "--automation-read-root", ".", "--automation-write-root", "."], &not_a_port("--automation-read-root", flag));
    rejects(&["--control"], "a value is required for '--control' but none was supplied");
    rejects(&["--control", "abc"], &not_a_port("abc", flag));
    rejects(&["--control=65536"], &not_a_port("65536", flag));
    rejects(&["--control="], &not_a_port("", flag));
    rejects(&["--control", "7979", "--control", "7980"], "the argument '--control' cannot be used multiple times");
    rejects_with_env(&[], &[("VECTORCRAFT_CONTROL_PORT", "abc")], &not_a_port("abc", "VECTORCRAFT_CONTROL_PORT"));
}

#[test]
fn version_wins_over_a_bad_control_port_variable() {
    let out = Command::new(crate::bin()).arg("--version").env("VECTORCRAFT_CONTROL_PORT", "abc").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("vectorcraft {}\n", env!("CARGO_PKG_VERSION")));
}
