//! `cargo xtask font-folder [--packaged] <dest> [<program>...]` writes the font folder that desktop packages install
//! beside the program into `<dest>`, as `crates/text/build.rs` assembles it for the build: the faces of the
//! `$CRAFT_FONTS_DIR` checkout's manifest under their paths below its `fonts/` folder, each with its
//! license beside it as `.txt` (the craft-fonts-build `Embed::serve` that build.rs uses), and the
//! `assets/fonts` files that `crates/text/build/font_folder.rs` lists in `bundled/`. The program
//! reads the folder from `fonts` beside the executable, `Contents/Resources/fonts` in a macOS bundle
//! or `share/vectorcraft/fonts` beside `bin` (`crates/text/src/font_folder.rs`).
//!
//! Without `CRAFT_FONTS_DIR` the folder holds only the `assets/fonts` files. `CRAFT_FONTS_REQUIRED=1`
//! makes a missing `CRAFT_FONTS_DIR` or a checkout that can't be read an error, as in build.rs.
//! Each `<program>` must hold the id of the folder it writes (`id.txt`). With `--packaged`, at least
//! one program is required, and each must carry the packaged build tag. The command checks every
//! program before it moves any file into `<dest>`.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

#[allow(dead_code)] // the crate and build.rs use the rest
#[path = "../../crates/text/build/font_folder.rs"]
mod list;

pub use list::EMBED_VAR;

/// The command: `<dest>` is the folder to write, and each `<program>` a program built for it.
pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    const USAGE: &str = "usage: cargo xtask font-folder <dest> [<program>...] or cargo xtask font-folder --packaged <dest> <program>...";
    let (packaged, args) = match args {
        ["--packaged", args @ ..] => (true, args),
        _ => (false, args),
    };
    let [dest, programs @ ..] = args else { return Err(USAGE.to_owned()) };
    if packaged && programs.is_empty() {
        return Err(USAGE.to_owned());
    }
    let programs: Vec<_> = programs.iter().map(Path::new).collect();
    let (bundled, craft) = write_from_env(root, Path::new(dest), &programs, packaged)?;
    println!("font-folder: wrote {bundled} bundled and {craft} craft-fonts font(s) into {dest}");
    Ok(())
}

/// Write the folder into `dest` from the workspace at `root` and the `CRAFT_FONTS_DIR` checkout (a
/// relative one is taken from `root`, as in build.rs), after checking the supplied programs.
/// If `packaged` is set, each program must carry the packaged build tag. Returns how many bundled
/// and craft-fonts faces.
pub fn write_from_env(root: &Path, dest: &Path, programs: &[&Path], packaged: bool) -> Result<(usize, usize), String> {
    let craft = std::env::var_os("CRAFT_FONTS_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let craft = craft.map(|dir| if dir.is_absolute() { dir } else { root.join(dir) });
    write(root, craft.as_deref(), dest, programs, None, packaged)
}

/// Write the folder into `dest` from the workspace at `root` and the craft-fonts checkout `craft`.
/// `required` overrides `CRAFT_FONTS_REQUIRED`. Returns how many bundled and craft-fonts faces.
fn write(
    root: &Path,
    craft: Option<&Path>,
    dest: &Path,
    programs: &[&Path],
    required: Option<bool>,
    packaged: bool,
) -> Result<(usize, usize), String> {
    if craft.is_none() && required.unwrap_or_else(|| std::env::var_os("CRAFT_FONTS_REQUIRED").is_some()) {
        return Err("CRAFT_FONTS_REQUIRED is set but CRAFT_FONTS_DIR is not".to_owned());
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    // Everything is written into a scratch folder inside `dest` (removed when `scratch` drops) and
    // then renamed into place, so a program that has a file of `dest` mapped keeps its old bytes.
    let scratch = tempfile::Builder::new().prefix(".font-folder-").tempdir_in(dest).map_err(|e| format!("scratch folder: {e}"))?;
    let staged = scratch.path().join("fonts");
    let assets = root.join("assets/fonts");
    for file in list::BUNDLED_FONTS.iter().chain(list::BUNDLED_LICENSES) {
        let to = staged.join(list::bundled_path(file));
        let folder = to.parent().ok_or_else(|| format!("{}: no parent folder", to.display()))?;
        std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        std::fs::copy(assets.join(file), &to).map_err(|e| format!("{}: {e}", assets.join(file).display()))?;
    }
    let entries = if let Some(craft) = craft {
        let embed = craft_fonts_build::Embed::new().dir(craft);
        let embed = match required {
            Some(required) => embed.required(required),
            None => embed,
        };
        // The table is not needed here: build.rs writes the one the program uses.
        embed.serve(&staged, "").write(scratch.path().join("folder.rs")).map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };
    let id = list::folder_id(&staged, entries.iter().map(|entry| (entry.file.as_str(), entry.sha256.as_str())))?;
    let id_file = staged.join(list::ID_FILE);
    std::fs::write(&id_file, format!("{id}\n")).map_err(|e| format!("{}: {e}", id_file.display()))?;
    for program in programs {
        check_program(program, &id, packaged)?;
    }
    move_into(&staged, dest)?;
    Ok((list::BUNDLED_FONTS.len(), entries.len()))
}

/// Check that every font folder id in `program` (one per architecture in a universal binary) is
/// `folder_id` and carries the packaged build tag if required.
fn check_program(program: &Path, folder_id: &str, packaged: bool) -> Result<(), String> {
    let path = program.display();
    let ids = File::open(program).and_then(|file| program_ids(file, 1024 * 1024)).map_err(|e| format!("{path}: {e}"))?;
    if ids.is_empty() {
        return Err(format!("{path} has no font folder id (built before the font folder, or not a VectorCraft program)"));
    }
    for (id, has_tag) in ids {
        if id == list::EMBEDDED_ID {
            return Err(format!("{path} compiles its fonts in (built with {}=1) and reads no font folder", list::EMBED_VAR));
        }
        if id != folder_id {
            return Err(format!(
                "{path} was built for font folder {id}, and this folder is {folder_id}: build the programs and the folder from the same CRAFT_FONTS_DIR checkout"
            ));
        }
        if packaged && !has_tag {
            return Err(format!(
                "{path} lacks the packaged build tag. Rebuild it with {}=1 or leave it unset and set a nonempty {}",
                list::PACKAGED_VAR,
                list::BUILD_SHA_VAR
            ));
        }
    }
    Ok(())
}

/// Find ids and their packaged build tags in chunks, retaining incomplete records for the next chunk.
fn program_ids(mut input: impl Read, chunk_size: u64) -> io::Result<Vec<(String, bool)>> {
    const HEX_LEN: usize = 16;
    let marker = list::ID_MARKER.as_bytes();
    let tag = list::PACKAGED_ID_TAG.as_bytes();
    // Keep all but one byte of the longest record, including the colon before the tag.
    let overlap = marker.len() + HEX_LEN + tag.len();
    let mut ids = Vec::new();
    let mut bytes = Vec::new();
    loop {
        let read = input.by_ref().take(chunk_size.max(1)).read_to_end(&mut bytes)?;
        let scan_len = if read == 0 { bytes.len() } else { bytes.len().saturating_sub(overlap) };
        for (offset, window) in bytes.windows(marker.len()).take(scan_len).enumerate() {
            if window != marker {
                continue;
            }
            let Some(value) = bytes.get(offset + marker.len()..) else { continue };
            let id = if value.starts_with(list::EMBEDDED_ID.as_bytes()) {
                list::EMBEDDED_ID
            } else if let Some(hex) = value.get(..HEX_LEN)
                && hex.iter().all(|&byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                && let Ok(id) = std::str::from_utf8(hex)
            {
                id
            } else {
                continue;
            };
            let has_tag = value.get(id.len()..).is_some_and(|suffix| matches!(suffix, [b':', tag_bytes @ ..] if tag_bytes.starts_with(tag)));
            ids.push((id.to_owned(), has_tag));
        }
        if read == 0 {
            return Ok(ids);
        }
        drop(bytes.drain(..scan_len));
    }
}

/// Rename every file below `from` to the same path below `to`, making folders as needed.
fn move_into(from: &Path, to: &Path) -> Result<(), String> {
    let entries = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", from.display()))?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().map_err(|e| format!("{}: {e}", source.display()))?.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
            move_into(&source, &target)?;
        } else {
            std::fs::rename(&source, &target).map_err(|e| format!("{} -> {}: {e}", source.display(), target.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
    }

    #[test]
    fn writes_the_bundled_fonts_and_the_craft_fonts_faces_with_their_licenses() {
        let base = std::env::temp_dir().join(format!("xtask-font-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let craft = base.join("craft-fonts");
        craft_checkout(&craft, b"font bytes");
        let dest = base.join("fonts");
        assert_eq!(write(&root(), Some(&craft), &dest, &[], Some(false), false).unwrap(), (list::BUNDLED_FONTS.len(), 1));
        assert_eq!(std::fs::read(dest.join("a/A-Regular.ttf")).unwrap(), b"font bytes");
        assert_eq!(std::fs::read(dest.join("a/OFL.txt")).unwrap(), b"license");
        for file in list::BUNDLED_FONTS.iter().chain(list::BUNDLED_LICENSES) {
            let copied = std::fs::read(dest.join(list::bundled_path(file))).unwrap();
            assert_eq!(copied, std::fs::read(root().join("assets/fonts").join(file)).unwrap(), "{file}");
        }
        assert!(!dest.join(list::bundled_path("SourceSans3-Regular.ttf")).exists(), "the compiled-in face is not copied");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A craft-fonts checkout in `craft` with one face whose file holds `bytes`.
    fn craft_checkout(craft: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(craft.join("fonts/a")).unwrap();
        std::fs::write(craft.join("fonts/a/A-Regular.ttf"), bytes).unwrap();
        std::fs::write(craft.join("fonts/a/OFL.txt"), b"license").unwrap();
        let sha = crate::sha256::hex(bytes);
        std::fs::write(
            craft.join("fonts/manifest.txt"),
            format!("A Sans | Regular | fonts/a/A-Regular.ttf | Arab | OFL-1.1 | fonts/a/OFL.txt | {sha} | https://example.invalid\n"),
        )
        .unwrap();
    }

    #[test]
    fn the_id_is_stable_and_detects_changed_craft_font_bytes() {
        let base = tempfile::tempdir().unwrap();
        let craft = base.path().join("craft-fonts");
        craft_checkout(&craft, b"old font");
        let (first, second) = (base.path().join("first"), base.path().join("second"));
        write(&root(), Some(&craft), &first, &[], Some(false), false).unwrap();
        let id = std::fs::read_to_string(first.join(list::ID_FILE)).unwrap();
        write(&root(), Some(&craft), &first, &[], Some(false), false).unwrap();
        assert_eq!(std::fs::read_to_string(first.join(list::ID_FILE)).unwrap(), id);
        craft_checkout(&craft, b"new font");
        write(&root(), Some(&craft), &second, &[], Some(false), false).unwrap();
        assert_ne!(std::fs::read_to_string(second.join(list::ID_FILE)).unwrap(), id);
    }

    #[test]
    fn the_id_detects_changed_bundled_font_bytes_at_the_same_size() {
        let base = tempfile::tempdir().unwrap();
        let dest = base.path().join("fonts");
        write(&root(), None, &dest, &[], Some(false), false).unwrap();
        let id = list::folder_id(&dest, std::iter::empty()).unwrap();
        let file = dest.join(list::bundled_path("Inter-Regular.ttf"));
        let mut bytes = std::fs::read(&file).unwrap();
        *bytes.first_mut().unwrap() ^= 1;
        std::fs::write(file, bytes).unwrap();
        assert_ne!(list::folder_id(&dest, std::iter::empty()).unwrap(), id);
    }

    #[test]
    fn the_id_hashes_craft_font_bytes_without_a_valid_manifest_digest() {
        let base = tempfile::tempdir().unwrap();
        let dest = base.path().join("fonts");
        write(&root(), None, &dest, &[], Some(false), false).unwrap();
        let file = dest.join("A.ttf");
        let original = b"old font";
        std::fs::write(&file, original).unwrap();
        let unchecked = [("fonts/A.ttf", "unchecked")];
        let digest = crate::sha256::hex(original);
        let checked = [("fonts/A.ttf", digest.as_str())];
        let unchecked_id = list::folder_id(&dest, unchecked).unwrap();
        let checked_id = list::folder_id(&dest, checked).unwrap();

        std::fs::write(file, b"new font").unwrap();
        assert_ne!(list::folder_id(&dest, unchecked).unwrap(), unchecked_id);
        assert_eq!(list::folder_id(&dest, checked).unwrap(), checked_id);
    }

    #[test]
    fn the_id_counts_each_manifest_file_once() {
        let base = tempfile::tempdir().unwrap();
        let dest = base.path().join("fonts");
        write(&root(), None, &dest, &[], Some(false), false).unwrap();
        std::fs::write(dest.join("A.ttc"), b"collection").unwrap();
        std::fs::write(dest.join("B.ttf"), b"font").unwrap();
        let a = ("fonts/A.ttc", "abc");
        let b = ("B.ttf", "def");
        assert_eq!(list::folder_id(&dest, [a, b]).unwrap(), list::folder_id(&dest, [b, a, a]).unwrap());
        let missing = list::folder_id(&dest, [("fonts/missing.ttf", "abc")]).unwrap_err();
        assert!(missing.contains("missing.ttf"), "{missing}");
    }

    #[test]
    fn finds_ids_across_chunks_and_ignores_invalid_markers() {
        let marker = list::ID_MARKER;
        let tag = list::PACKAGED_ID_TAG;
        let first = "0123456789abcdef";
        let second = "fedcba9876543210";
        let bytes = format!("bin{marker}{first}\0{marker}0123456789ABCDEFX\0{marker}{second}:{tag}");
        assert_eq!(program_ids(bytes.as_bytes(), 7).unwrap(), [(first.to_owned(), false), (second.to_owned(), true)]);
        let embedded = format!("bin{marker}{}", list::EMBEDDED_ID);
        assert_eq!(program_ids(embedded.as_bytes(), 7).unwrap(), [(list::EMBEDDED_ID.to_owned(), false)]);
    }

    #[test]
    fn only_programs_built_for_the_folder_allow_its_files_to_be_installed() {
        let base = tempfile::tempdir().unwrap();
        let dest = base.path().join("fonts");
        let program = base.path().join("vectorcraft");
        let marker = list::ID_MARKER;
        let reference = base.path().join("reference");
        write(&root(), None, &reference, &[], Some(false), false).unwrap();
        let id = std::fs::read_to_string(reference.join(list::ID_FILE)).unwrap();
        let id = id.trim();
        let wrong = if id == "0123456789abcdef" { "fedcba9876543210" } else { "0123456789abcdef" };
        let embedded = list::EMBEDDED_ID;
        for (bytes, reason) in [
            (format!("{marker}{wrong}"), wrong),
            (format!("{marker}{embedded}"), list::EMBED_VAR),
            ("no font folder id here".to_owned(), "built before the font folder"),
            (format!("{marker}{id}\0{marker}{wrong}"), wrong),
        ] {
            std::fs::write(&program, bytes).unwrap();
            let error = write(&root(), None, &dest, &[&program], Some(false), false).unwrap_err();
            assert!(error.contains(reason), "{error}");
            assert!(std::fs::read_dir(&dest).unwrap().next().is_none());
        }
        std::fs::write(&program, format!("{marker}{id}\0{marker}{id}")).unwrap();
        write(&root(), None, &dest, &[&program], Some(false), false).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join(list::ID_FILE)).unwrap().trim(), id);
    }

    fn reference_id(root: &Path, base: &Path) -> String {
        let reference = base.join("reference");
        write(root, None, &reference, &[], Some(false), false).unwrap();
        std::fs::read_to_string(reference.join(list::ID_FILE)).unwrap().trim().to_owned()
    }

    #[test]
    fn packaged_mode_refuses_a_program_with_an_untagged_id() {
        let root = root();
        let base = tempfile::tempdir().unwrap();
        let dest = base.path().join("fonts");
        let program = base.path().join("vectorcraft");
        let id = reference_id(&root, base.path());
        let marked_id = format!("{}{id}", list::ID_MARKER);
        std::fs::write(&program, &marked_id).unwrap();
        let error = write(&root, None, &dest, &[&program], Some(false), true).unwrap_err();
        assert!(error.contains(program.to_str().unwrap()) && error.contains("VECTORCRAFT_PACKAGED=1"), "{error}");
        assert!(std::fs::read_dir(&dest).unwrap().next().is_none());
        write(&root, None, &dest, &[&program], Some(false), false).unwrap();

        let tag = list::PACKAGED_ID_TAG;
        std::fs::write(&program, format!("{marked_id}:{tag}\0{marked_id}")).unwrap();
        let mixed_dest = base.path().join("mixed");
        let error = write(&root, None, &mixed_dest, &[&program], Some(false), true).unwrap_err();
        assert!(error.contains("VECTORCRAFT_PACKAGED=1"), "{error}");
        assert!(std::fs::read_dir(&mixed_dest).unwrap().next().is_none());
    }

    #[test]
    fn packaged_mode_accepts_a_program_with_a_tagged_id() {
        let root = root();
        let base = tempfile::tempdir().unwrap();
        let dest = base.path().join("fonts");
        let program = base.path().join("vectorcraft");
        let id = reference_id(&root, base.path());
        std::fs::write(&program, format!("{}{id}:{}", list::ID_MARKER, list::PACKAGED_ID_TAG)).unwrap();
        write(&root, None, &dest, &[&program], Some(false), true).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join(list::ID_FILE)).unwrap().trim(), id);
    }

    #[test]
    fn packaged_mode_still_requires_a_destination() {
        let error = run(&root(), &["--packaged"]).unwrap_err();
        assert!(error.starts_with("usage:"), "{error}");
    }

    #[test]
    fn packaged_mode_requires_a_program_before_creating_the_destination() {
        let base = tempfile::tempdir().unwrap();
        let dest = base.path().join("fonts");
        let error = run(&root(), &["--packaged", dest.to_str().unwrap()]).unwrap_err();
        assert!(error.starts_with("usage:"), "{error}");
        assert!(!dest.exists());
    }

    #[cfg(unix)]
    #[test]
    fn writing_again_replaces_files_without_changing_the_old_ones() {
        let base = std::env::temp_dir().join(format!("xtask-font-folder-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (craft, dest) = (base.join("craft-fonts"), base.join("fonts"));
        craft_checkout(&craft, b"old font bytes");
        write(&root(), Some(&craft), &dest, &[], Some(false), false).unwrap();
        let mut open = std::fs::File::open(dest.join("a/A-Regular.ttf")).unwrap();
        craft_checkout(&craft, b"new");
        write(&root(), Some(&craft), &dest, &[], Some(false), false).unwrap();
        assert_eq!(std::fs::read(dest.join("a/A-Regular.ttf")).unwrap(), b"new");
        let mut old = Vec::new();
        open.read_to_end(&mut old).unwrap();
        assert_eq!(old, b"old font bytes", "a file opened before keeps its bytes");
        let left: Vec<_> =
            std::fs::read_dir(&dest).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().starts_with('.')).collect();
        assert!(left.is_empty(), "the scratch folder is removed: {left:?}");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn without_craft_fonts_the_folder_holds_the_bundled_fonts() {
        let dest = std::env::temp_dir().join(format!("xtask-font-folder-bundled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dest);
        assert_eq!(write(&root(), None, &dest, &[], Some(false), false).unwrap(), (list::BUNDLED_FONTS.len(), 0));
        assert!(dest.join(list::bundled_path("Inter-Regular.ttf")).is_file());
        let _ = std::fs::remove_dir_all(dest);
    }

    #[test]
    fn a_required_folder_without_craft_fonts_is_an_error() {
        let dest = std::env::temp_dir().join(format!("xtask-font-folder-required-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dest);
        assert!(write(&root(), None, &dest, &[], Some(true), false).is_err());
        let _ = std::fs::remove_dir_all(dest);
    }

    #[test]
    fn a_missing_destination_argument_is_an_error() {
        assert!(run(&root(), &[]).is_err());
    }
}
