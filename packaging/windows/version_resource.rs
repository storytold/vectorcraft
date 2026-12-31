// Shared by the build scripts of the command line program and the thumbnail handler, which only stable
// packages contain.

/// Embeds VERSIONINFO for `file` when the target is Windows. A missing resource compiler is a warning,
/// so a cross-compile still links, unless `VECTORCRAFT_REQUIRE_WINRES` is set.
pub fn embed(file: &str, internal_name: &str, description: &str) -> Result<(), String> {
    println!("cargo:rerun-if-changed=../../packaging/windows/version_resource.rs");
    println!("cargo:rerun-if-env-changed=VECTORCRAFT_REQUIRE_WINRES");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return Ok(());
    }
    let mut res = winresource::WindowsResource::new();
    res.set("ProductName", "VectorCraft")
        .set("FileDescription", description)
        .set("CompanyName", "Learning Machines LLC")
        .set("LegalCopyright", "Copyright (c) the VectorCraft authors. MIT OR Apache-2.0.")
        .set("OriginalFilename", file)
        .set("InternalName", internal_name);
    if std::path::Path::new(file).extension().is_some_and(|ext| ext == "dll") {
        // `VFT_DLL` (https://learn.microsoft.com/en-us/windows/win32/menurc/versioninfo-resource).
        res.set_version_info(winresource::VersionInfo::FILETYPE, 2);
    }
    if let Err(e) = res.compile() {
        if std::env::var_os("VECTORCRAFT_REQUIRE_WINRES").is_some() {
            return Err(format!("embedding the version resource of {file} failed: {e}"));
        }
        println!("cargo:warning={file} built without a version resource: {e}");
    }
    Ok(())
}
