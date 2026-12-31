//! Windows targets: embeds the version resource of `vectorcraft-cli.exe`.

#[path = "../../packaging/windows/version_resource.rs"]
mod version_resource;

fn main() -> Result<(), String> {
    println!("cargo:rerun-if-changed=build.rs");
    version_resource::embed("vectorcraft-cli.exe", "vectorcraft-cli", "VectorCraft command line")
}
