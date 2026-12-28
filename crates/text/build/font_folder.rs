//! The font folder that desktop builds install beside the program: which `assets/fonts` files it
//! holds and where. Shared by `build.rs`, the crate (`#[path]`-included by both, so it has no
//! dependencies) and `xtask/src/font_folder.rs`, which copies the folder into a package.
//!
//! The folder holds the craft-fonts faces under their checkout paths below `fonts/`
//! (`noto-sans-arabic/NotoSansArabic.ttf`, with `OFL.txt` beside each), as craft-fonts-build's
//! `Embed::serve` copies them, and the files of [`BUNDLED_FONTS`] and [`BUNDLED_LICENSES`] in
//! [`BUNDLED_DIR`].

use std::collections::BTreeMap;
use std::path::Path;

/// Where `build.rs` assembles the folder, under its `OUT_DIR`.
pub const BUILD_DIR: &str = "font-folder";

/// The folder's name beside the program, and under `share/vectorcraft` and `Resources`.
pub const NAME: &str = "fonts";

/// The environment variable that names the folder instead.
pub const DIR_VAR: &str = "VECTORCRAFT_FONTS_DIR";

/// The build environment variable that, set to `1`, compiles every face into a desktop build
/// instead of reading the folder.
pub const EMBED_VAR: &str = "VECTORCRAFT_EMBED_FONTS";

/// A value of `1` makes a packaged build. When unset, a nonempty [`BUILD_SHA_VAR`] makes a packaged
/// build. Any other value keeps the build's own font folder in runtime lookup.
pub const PACKAGED_VAR: &str = "VECTORCRAFT_PACKAGED";

/// The source commit that the packaging scripts and the release and nightly builds set.
pub const BUILD_SHA_VAR: &str = "VECTORCRAFT_BUILD_SHA";

/// The file that holds the folder's id.
pub const ID_FILE: &str = "id.txt";

/// The prefix of the font folder id stored in the program.
pub const ID_MARKER: &str = "vectorcraft-font-folder-id:";

/// The tag after the final colon of a marked font folder id in a packaged program.
pub const PACKAGED_ID_TAG: &str = "vectorcraft-packaged";

/// The id of a build that compiles every face in.
pub const EMBEDDED_ID: &str = "embedded";

/// The folder's subfolder for the `assets/fonts` files.
pub const BUNDLED_DIR: &str = "bundled";

/// The `assets/fonts` faces the folder holds, in the order the font database loads them after
/// `SourceSans3-Regular.ttf`, which desktop builds still compile in.
pub const BUNDLED_FONTS: &[&str] = &[
    "SourceSans3-Semibold.ttf",
    "SourceSans3-Bold.ttf",
    "SourceSans3-It.ttf",
    "SourceSerif4-Regular.ttf",
    "Inter-Regular.ttf",
    "Inter-Medium.ttf",
    "Inter-SemiBold.ttf",
    "JetBrainsMono-Regular.ttf",
];

/// The license files of [`BUNDLED_FONTS`], from `assets/fonts`.
pub const BUNDLED_LICENSES: &[&str] = &["OFL-SourceSans3.txt", "OFL-SourceSerif4.txt", "OFL-Inter.txt", "OFL-JetBrainsMono.txt"];

/// The path of `file` (one of [`BUNDLED_FONTS`] or [`BUNDLED_LICENSES`]) in the folder.
pub fn bundled_path(file: &str) -> String {
    format!("{BUNDLED_DIR}/{file}")
}

/// The path where `Embed::serve` copies a manifest file.
pub fn served_path(file: &str) -> &str {
    file.strip_prefix("fonts/").unwrap_or(file)
}

/// The FNV-1a hash of the sorted lines of paths, sizes, and hashes of the files the program reads.
/// A craft-fonts file uses its manifest SHA-256 hash when that is 64 hexadecimal digits. The other
/// craft-fonts files and the bundled files use FNV-1a hashes of their bytes.
pub fn folder_id<'a>(dir: &Path, craft: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<String, String> {
    let files: BTreeMap<_, _> = craft.into_iter().map(|(file, sha)| (served_path(file), sha)).collect();
    let mut lines = Vec::new();
    for (path, sha) in files {
        let file = dir.join(path);
        if sha.len() == 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            let size = file.metadata().map_err(|e| format!("{}: {e}", file.display()))?.len();
            lines.push(format!("{path}\t{size}\t{sha}\n"));
        } else {
            let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let size = bytes.len();
            let hash = fnv1a(bytes);
            lines.push(format!("{path}\t{size}\t{hash:016x}\n"));
        }
    }
    for name in BUNDLED_FONTS {
        let path = bundled_path(name);
        let file = dir.join(&path);
        let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let size = bytes.len();
        let hash = fnv1a(bytes);
        lines.push(format!("{path}\t{size}\t{hash:016x}\n"));
    }
    lines.sort_unstable();
    let hash = fnv1a(lines.into_iter().flat_map(String::into_bytes));
    Ok(format!("{hash:016x}"))
}

/// The 64-bit FNV-1a hash of `bytes`.
fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf29ce484222325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3))
}
