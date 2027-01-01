//! Fixes the version that `vectorcraft-cli --version` reports, as the desktop app's build script does
//! for the app: the package version, or the feed identity of a Nightly build. For Windows targets it
//! also sets the stack of the first thread and embeds the version resource of `vectorcraft-cli.exe`.

#[allow(dead_code)] // the desktop app's build script uses the rest
#[path = "../vectorcraft/src/build_channel.rs"]
mod build_channel;
#[path = "../../packaging/windows/version_resource.rs"]
mod version_resource;
#[path = "../vectorcraft/windows_stack.rs"]
mod windows_stack;

fn main() -> Result<(), String> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../vectorcraft/windows_stack.rs");
    windows_stack::reserve();
    for name in build_channel::VARIABLES {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let (_, version) = build_channel::built_version(|name| std::env::var(name))?;
    println!("cargo:rustc-env=VECTORCRAFT_BUILT_VERSION={version}");
    version_resource::embed("vectorcraft-cli.exe", "vectorcraft-cli", "VectorCraft command line")
}
