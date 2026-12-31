//! Cargo's rustc wrapper for a packaging build that is split into stages (packaging/build-stage.sh
//! and packaging/windows/build-stage.ps1 compile it with `rustc` and set the variables below).
//!
//! Cargo runs `stage-rustc <rustc> <args>...`. Both stages run the same `cargo build` command, so
//! every crate has the same features and flags in both. `VECTORCRAFT_STAGE` selects what is compiled:
//!
//! - `libraries`: everything except the programs. A program is a binary or a DLL of a package named
//!   with `-p`. The wrapper reports success for it and writes no file, and Cargo builds a unit
//!   without output files again in the next run.
//! - `link`: only the programs. A compile of any other crate fails, which ends the build.
//!
//! Cargo sets `CARGO_CRATE_NAME` for every crate it compiles. An invocation without it (`rustc -vV`,
//! or a build script that tests the compiler) runs unchanged. `VECTORCRAFT_STAGE_INNER_WRAPPER` names
//! the wrapper that was set before this one, which then runs rustc.

use std::env;
use std::ffi::{OsStr, OsString};
use std::process::{Command, ExitCode};

const STAGE: &str = "VECTORCRAFT_STAGE";
const INNER: &str = "VECTORCRAFT_STAGE_INNER_WRAPPER";

/// The arguments as text, with those of an `@file` in its place: Cargo passes a command line that
/// is too long for the system as a file with one argument per line.
fn expanded(args: &[OsString]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for arg in args {
        let arg = arg.to_string_lossy();
        match arg.strip_prefix('@') {
            Some(path) => {
                let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read the argument file {path}: {e}"))?;
                out.extend(text.lines().map(str::to_owned));
            }
            None => out.push(arg.into_owned()),
        }
    }
    Ok(out)
}

/// Whether rustc makes one of the programs: a binary or a DLL, but not a build script.
fn is_program(name: &str, args: &[String], primary: bool) -> bool {
    let program_type = args.windows(2).any(|w| w[0] == "--crate-type" && matches!(w[1].as_str(), "bin" | "cdylib"));
    primary && program_type && !name.starts_with("build_script_")
}

/// Whether this stage leaves the crate `name` out, or the message that ends the build.
fn left_out(stage: &str, name: &str, program: bool) -> Result<bool, String> {
    match (stage, program) {
        ("libraries", program) => Ok(program),
        ("link", true) => Ok(false),
        ("link", false) => Err(format!(
            "the link stage would compile the crate {name} again: the target folder, the sources' file times, the compiler or the \
             build's environment differ from the libraries stage"
        )),
        _ => Err(format!("{STAGE} must be libraries or link, not {stage:?}")),
    }
}

fn run() -> Result<ExitCode, String> {
    let argv: Vec<OsString> = env::args_os().skip(1).collect();
    let (rustc, args) = argv.split_first().ok_or("cargo passed no rustc to run")?;
    if let Ok(name) = env::var("CARGO_CRATE_NAME") {
        let stage = env::var(STAGE).unwrap_or_default();
        let program = is_program(&name, &expanded(args)?, env::var_os("CARGO_PRIMARY_PACKAGE").is_some());
        if left_out(&stage, &name, program)? {
            return Ok(ExitCode::SUCCESS);
        }
    }
    let inner = env::var_os(INNER).filter(|wrapper| !wrapper.is_empty());
    let mut command = Command::new(inner.as_deref().unwrap_or(rustc));
    if inner.is_some() {
        command.arg(rustc);
    }
    let status = command.args(args).status().map_err(|e| format!("cannot run {}: {e}", OsStr::display(command.get_program())))?;
    Ok(status.code().and_then(|code| u8::try_from(code).ok()).map_or(ExitCode::FAILURE, ExitCode::from))
}

fn main() -> ExitCode {
    run().unwrap_or_else(|message| {
        eprintln!("error: {message}");
        ExitCode::FAILURE
    })
}
