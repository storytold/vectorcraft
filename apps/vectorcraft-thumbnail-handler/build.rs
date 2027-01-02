//! MSVC targets: links the DLL with `exports.def`, which marks the four COM entry points PRIVATE.
//! The DLL still exports them by name; the import library leaves them out, and the linker does not
//! print LNK4104 for them. Other targets build the DLL as before.
//! Windows targets: embeds the DLL's version resource.

#[path = "../../packaging/windows/version_resource.rs"]
mod version_resource;

fn main() -> Result<(), String> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=exports.def");
    version_resource::embed("vectorcraft_thumbnail_handler.dll", "vectorcraft_thumbnail_handler", "VectorCraft thumbnail handler")?;
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return Ok(());
    }
    let dir = std::env::var("CARGO_MANIFEST_DIR").map_err(|e| format!("CARGO_MANIFEST_DIR: {e}"))?;
    let def = std::path::Path::new(&dir).join("exports.def");
    println!("cargo:rustc-cdylib-link-arg=/DEF:{}", def.display());
    Ok(())
}
