//! For Windows targets: sets the stack of the first thread and embeds the version resource of
//! `vectorcraft-cli.exe`.

#[path = "../../packaging/windows/version_resource.rs"]
mod version_resource;
#[path = "../vectorcraft/windows_stack.rs"]
mod windows_stack;

fn main() -> Result<(), String> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../vectorcraft/windows_stack.rs");
    windows_stack::reserve();
    version_resource::embed("vectorcraft-cli.exe", "vectorcraft-cli", "VectorCraft command line")
}
