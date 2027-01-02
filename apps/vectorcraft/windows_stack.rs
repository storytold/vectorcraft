//! Shared by the build scripts of `vectorcraft` and `vectorcraft-cli`.

/// Gives the first thread of this package's programs 8 MiB of stack on Windows, as macOS and most Linux
/// systems do. The linker's default is 1 MiB, and the desktop app draws its window and runs its commands
/// on that thread. `packaging/windows/package.ps1` and `nightly.ps1` check it in the built files.
pub fn reserve() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    println!("cargo:rustc-link-arg-bins={}", if msvc { "/STACK:8388608" } else { "-Wl,--stack,8388608" });
}
