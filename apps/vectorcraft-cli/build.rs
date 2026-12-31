//! Fixes the version that `vectorcraft-cli --version` reports, as the desktop app's build script does
//! for the app: the package version, or the feed identity of a Nightly build.

#[allow(dead_code)] // the desktop app's build script uses the rest
#[path = "../vectorcraft/src/build_channel.rs"]
mod build_channel;

fn main() -> Result<(), String> {
    println!("cargo:rerun-if-changed=build.rs");
    for name in build_channel::VARIABLES {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let (_, version) = build_channel::built_version(|name| std::env::var(name))?;
    println!("cargo:rustc-env=VECTORCRAFT_BUILT_VERSION={version}");
    Ok(())
}
