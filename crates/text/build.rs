//! The optional craft-fonts build input (https://github.com/storytold/craft-fonts,
//! `docs/integration.md`): with `CRAFT_FONTS_DIR=<checkout>` set, every font in its
//! `fonts/manifest.txt` goes into `CRAFT_FONTS`; unset, `CRAFT_FONTS` is empty and the app uses its
//! own and the installed fonts. Desktop builds embed only the Noto Sans Condensed SemiBold row of
//! the checkout's `fonts/latin-manifest.txt` (`Embed::tab_face`), which document tab titles draw in
//! (a checkout without it gives a warning). They copy the manifest's faces into the font folder
//! (`OUT_DIR/font-folder`, `Embed::serve`) and write their table, `craft_fonts_folder.rs`; the
//! program reads them from the folder installed beside it (`src/font_folder.rs`). The folder also
//! holds the `assets/fonts` files that `build/font_folder.rs` lists (`font_folder_bundled.rs`).
//! `CRAFT_FONTS_REQUIRED=1` turns a bad checkout into a build error (release builds). Nothing is
//! fetched: the build reads only the local checkout. With `VECTORCRAFT_EMBED_FONTS=1` a desktop build
//! compiles every face in and has no font folder (the nightly builds, and `cargo install`).
//!
//! Every face compiled in is stored deflated (`Embed::pack`, `pack_file`) and unpacked in memory when its glyphs are
//! first used. The files of the font folder are not compressed: the program maps them.
//!
//! Web (wasm32) builds embed only the UI font, BIZ UDPGothic Regular (~4.7 MB): the browser has no
//! system fonts, and all four fonts (~24 MB) would push the `.wasm` past static hosts' per-file
//! limits (Cloudflare Pages: 25 MiB).
//!
//! It also writes `WEB_FONTS`: the faces listed in `web-fonts.txt`, which web builds fetch from
//! `fonts/<sha16>/` beside the wasm instead of embedding (`cargo xtask web-fonts` copies them
//! there; `apps/vectorcraft-web/src/fonts.rs` fetches them). A list line the manifest lacks is left
//! out with a warning, never an error, and never costs the desktop its fonts. Web builds also get
//! The interface font table, `SERVED_FONTS`, uses the same content-addressed URLs as `WEB_FONTS`.
//! `LANGUAGE_NAME_FACES` embeds a few kilobytes cut from the Chinese face
//! (`build/language_names.rs`), so listing the languages does not fetch that face.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use craft_fonts_build::{Embed, ManifestEntry};

#[path = "build/web_fonts.rs"]
mod web_fonts;

#[path = "build/language_names.rs"]
mod language_names;

#[path = "src/sfnt.rs"]
mod sfnt;

#[allow(dead_code)] // the crate and xtask use the rest
#[path = "build/font_folder.rs"]
mod font_folder;

fn main() {
    println!("cargo::rerun-if-env-changed=CRAFT_FONTS_DIR");
    println!("cargo::rerun-if-env-changed=CRAFT_FONTS_REQUIRED");
    println!("cargo::rerun-if-changed=web-fonts.txt");
    println!("cargo::rerun-if-changed=build/web_fonts.rs");
    println!("cargo::rerun-if-changed=build/font_folder.rs");
    println!("cargo::rerun-if-changed=build/language_names.rs");
    println!("cargo::rerun-if-changed=src/sfnt.rs");
    let required = std::env::var_os("CRAFT_FONTS_REQUIRED").is_some();
    let dir = std::env::var_os("CRAFT_FONTS_DIR").filter(|d| !d.is_empty()).map(|d| from_workspace(PathBuf::from(d)));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default());
    let wasm = craft_fonts_build::target_is_wasm();
    let fonts = || {
        let embed = Embed::new().required(required);
        match &dir {
            Some(dir) => embed.dir(dir),
            None => embed,
        }
    };
    println!("cargo::rerun-if-env-changed={}", font_folder::EMBED_VAR);
    println!("cargo::rustc-check-cfg=cfg(embedded_fonts)");
    // `VECTORCRAFT_EMBED_FONTS=1` compiles every face into a desktop build, as web builds are.
    let embed_all = !wasm && std::env::var_os(font_folder::EMBED_VAR).is_some_and(|v| v == "1");
    if embed_all {
        println!("cargo::rustc-cfg=embedded_fonts");
    }
    println!("cargo::rerun-if-env-changed={}", font_folder::PACKAGED_VAR);
    println!("cargo::rerun-if-env-changed={}", font_folder::BUILD_SHA_VAR);
    println!("cargo::rustc-check-cfg=cfg(font_folder_packaged)");
    let packaged = match std::env::var_os(font_folder::PACKAGED_VAR) {
        Some(value) => value == "1",
        None => std::env::var_os(font_folder::BUILD_SHA_VAR).is_some_and(|value| !value.is_empty()),
    };
    if packaged {
        println!("cargo::rustc-cfg=font_folder_packaged");
    }
    let embedded = if wasm {
        fonts().filter(|f| f.family == WEB_FONT.0 && f.style == WEB_FONT.1)
    } else if embed_all {
        fonts().tab_face()
    } else {
        // Only the condensed face for document tab titles. A table of that face alone has no
        // manifest face, which a required build refuses, so it is written unrequired; the check
        // below keeps a required build's errors for the tab-title row.
        if required
            && let Err(e) = fonts().filter(|_| false).tab_face().write("craft_fonts_tab_check.rs")
            && !matches!(e, craft_fonts_build::Error::NoFaces { .. })
        {
            println!("cargo::error={e}");
        }
        fonts().required(false).filter(|_| false).tab_face()
    };
    // The checked manifest rows this build ships, one of which the language names are cut from.
    let mut shipped: Vec<ManifestEntry> = Vec::new();
    match embedded.pack().write("craft_fonts.rs") {
        Ok(entries) => shipped.extend(entries),
        Err(e) => println!("cargo::error={e}"),
    }
    let compiled_in = if wasm || embed_all { font_folder::BUNDLED_FONTS } else { &[] };
    write_if_changed(&out.join("bundled_fonts.rs"), &packed_bundled_fonts(compiled_in, &out));
    if !wasm {
        let folder = out.join(font_folder::BUILD_DIR);
        let roles_path = out.join("craft_fonts_folder_roles.rs");
        let id = if embed_all {
            write_if_changed(&out.join("craft_fonts_folder.rs"), "&[]\n");
            write_if_changed(&roles_path, "&[]\n");
            write_if_changed(&out.join("font_folder_bundled.rs"), "&[]\n");
            Ok(font_folder::EMBEDDED_ID.to_owned())
        } else {
            let mut roles = String::from("&[\n");
            let entries = match fonts().serve(&folder, "").write("craft_fonts_folder.rs") {
                Ok(entries) => entries,
                Err(e) => {
                    println!("cargo::error={e}");
                    Vec::new()
                }
            };
            for entry in &entries {
                if let Some(role) = &entry.role {
                    let _ = writeln!(roles, "    ({:?}, {:?}, {}, {role:?}),", entry.family, entry.style, entry.index);
                }
            }
            roles.push_str("]\n");
            write_if_changed(&roles_path, &roles);
            write_if_changed(&out.join("font_folder_bundled.rs"), &bundled_files(&folder));
            let id = font_folder::folder_id(&folder, entries.iter().map(|entry| (entry.file.as_str(), entry.sha256.as_str())));
            shipped.extend(entries);
            id
        };
        match id {
            Ok(id) => {
                if !embed_all {
                    let path = folder.join(font_folder::ID_FILE);
                    write_if_changed(&path, &format!("{id}\n"));
                }
                let mut marked_id = format!("{}{id}", font_folder::ID_MARKER);
                if packaged {
                    let _ = write!(marked_id, ":{}", font_folder::PACKAGED_ID_TAG);
                }
                write_if_changed(&out.join("font_folder_id.rs"), &format!("{marked_id:?}"));
            }
            Err(e) => println!("cargo::error=font folder id: {e}"),
        }
    }
    let mut web = String::new();
    let mut served_url_rewrites = Vec::new();
    if let Some(dir) = &dir {
        // Separately: a bad web list must not cost the desktop build its craft fonts. A listed face
        // the checkout lacks (an older craft-fonts pin) is left out with a warning, never an error,
        // so the apps don't depend on which craft-fonts commit CI pins: that build just fetches
        // fewer fonts.
        match web_font_entries(dir) {
            Ok(entries) => {
                web = entries.generated;
                served_url_rewrites = entries.served_url_rewrites;
                if !entries.missing.is_empty() {
                    let msg = format!("{} not in CRAFT_FONTS_DIR={} (an older craft-fonts?)", entries.missing.join(", "), dir.display());
                    println!("cargo::warning=web build won't fetch: {msg}");
                }
            }
            Err(e) if required => println!("cargo::error=web-fonts.txt: {e}"),
            Err(e) => println!("cargo::warning=web build fetches no craft fonts: web-fonts.txt: {e}"),
        }
    }
    write_if_changed(&out.join("web_fonts.rs"), &format!("&[\n{web}]\n"));
    if wasm {
        let served = match read_list().and_then(|list| web_fonts::interface_faces(&list)) {
            Ok(faces) => fonts()
                .filter(move |f| faces.iter().any(|(family, style)| f.family == *family && f.style == *style))
                .serve(out.join("served"), "fonts/ui/")
                .write("craft_fonts_served.rs")
                .map_err(|e| e.to_string())
                .and_then(|entries| {
                    rewrite_served_urls(&out.join("craft_fonts_served.rs"), &served_url_rewrites)?;
                    Ok(entries)
                }),
            Err(e) => Err(e),
        };
        match served {
            Ok(entries) => shipped.extend(entries),
            Err(e) => println!("cargo::error={e}"),
        }
    }
    let names = dir.as_deref().map_or(Ok(None), |dir| language_name_face(dir, &shipped, &out)).unwrap_or_else(|e| {
        let kind = if required { "error" } else { "warning" };
        println!("cargo::{kind}=language names: {e}");
        None
    });
    write_if_changed(&out.join("language_name_faces.rs"), &format!("&[{}]\n", names.unwrap_or_default()));
}

/// Rebind the provider-generated interface metadata to the packaged font URLs.
fn rewrite_served_urls(path: &Path, rewrites: &[(String, String)]) -> Result<(), String> {
    let old = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let src = web_fonts::shared_served_urls(&old, rewrites)?;
    if old != src {
        std::fs::write(path, src).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

/// Cut the face of the language names ([`language_names`]) from its source in the checkout `dir`,
/// write it to `out` and return its `EmbeddedFace` initialiser; `None` when the build ships no such
/// source (an older craft-fonts checkout).
fn language_name_face(dir: &Path, shipped: &[ManifestEntry], out: &Path) -> Result<Option<String>, String> {
    let (family, style) = language_names::SOURCE;
    let Some(source) = shipped.iter().find(|entry| entry.family == family && entry.style == style) else { return Ok(None) };
    let path = dir.join(&source.file);
    let font = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let face = language_names::cut(&font, source.index, language_names::CHARS).map_err(|e| format!("{}: {e}", path.display()))?;
    let to = out.join("language-names.otf");
    if !std::fs::read(&to).is_ok_and(|old| old == face) {
        std::fs::write(&to, &face).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    let to = to.to_str().ok_or("OUT_DIR is not UTF-8")?;
    Ok(Some(format!("EmbeddedFace::new(\"{family} language names\", {style:?}, &[\"Hans\", \"Hang\"], include_bytes!({to:?}))")))
}

/// The table of the `assets/fonts` faces compiled in: `SourceSans3-Regular.ttf`, then `others`, deflated, each named by
/// its file (`Inter-Regular.ttf` is Inter Regular). Empty without the `bundled-fonts` feature. A file that can't be
/// packed is a build error.
fn packed_bundled_fonts(others: &[&str], out: &Path) -> String {
    if std::env::var_os("CARGO_FEATURE_BUNDLED_FONTS").is_none() {
        return "&[]\n".to_owned();
    }
    let assets = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default()).join("../../assets/fonts");
    let mut table = format!("{{\nstatic FACES: [PackedFace; {}] = [\n", others.len() + 1);
    for file in std::iter::once(&"SourceSans3-Regular.ttf").chain(others) {
        let name = file.strip_suffix(".ttf").and_then(|stem| stem.split_once('-'));
        let Some((family, style)) = name.filter(|(family, style)| !family.is_empty() && !style.is_empty()) else {
            println!("cargo::error=invalid bundled font file name {file:?}: expected Family-Style.ttf with a non-empty family and style");
            continue;
        };
        match craft_fonts_build::pack_file(assets.join(file), out.join("bundled-fonts")) {
            Ok(font) => {
                let _ = writeln!(table, "    PackedFace::new({family:?}, {style:?}, &[\"Latn\", \"Grek\", \"Cyrl\"], {font}),");
            }
            Err(e) => println!("cargo::error={e}"),
        }
    }
    table.push_str("];\n&FACES\n}\n");
    table
}

/// Write `src` to `path` unless it already holds it. Unchanged output keeps its mtime: rewritten
/// just before this crate compiles, it can read as newer than that compile where cargo's recorded
/// times lose their sub-second part (ecryptfs home directories), and the next build would compile
/// this crate and everything above it again.
fn write_if_changed(path: &Path, src: &str) {
    if std::fs::read_to_string(path).is_ok_and(|old| old == src) {
        return;
    }
    if let Err(e) = std::fs::write(path, src) {
        println!("cargo::error=writing {}: {e}", path.display());
    }
}

/// Copy the `assets/fonts` files of [`font_folder::BUNDLED_FONTS`] and
/// [`font_folder::BUNDLED_LICENSES`] into `folder`, and return the table of the fonts' paths and
/// sizes (`font_folder_bundled.rs`). A file that can't be read or copied is a build error.
fn bundled_files(folder: &Path) -> String {
    let crate_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let assets = crate_dir.join("../../assets/fonts");
    let mut table = String::from("&[\n");
    for (file, is_font) in font_folder::BUNDLED_FONTS.iter().map(|f| (f, true)).chain(font_folder::BUNDLED_LICENSES.iter().map(|f| (f, false))) {
        let from = assets.join(file);
        println!("cargo::rerun-if-changed={}", from.display());
        let rel = font_folder::bundled_path(file);
        let to = folder.join(&rel);
        let bytes = match std::fs::read(&from) {
            Ok(bytes) => bytes,
            Err(e) => {
                println!("cargo::error=reading {}: {e}", from.display());
                continue;
            }
        };
        if !std::fs::read(&to).is_ok_and(|old| old == bytes) {
            let written = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&to, &bytes));
            if let Err(e) = written {
                println!("cargo::error=writing {}: {e}", to.display());
            }
        }
        if is_font {
            let _ = writeln!(table, "    ({rel:?}, {}),", bytes.len());
        }
    }
    table.push_str("]\n");
    table
}

/// A relative `CRAFT_FONTS_DIR` is taken from the workspace root (where `cargo` is usually run),
/// not from this crate's directory, which is where build scripts run.
fn from_workspace(dir: PathBuf) -> PathBuf {
    if dir.is_absolute() {
        return dir;
    }
    let crate_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    // The workspace root is two levels above `crates/text`.
    crate_dir.ancestors().nth(2).unwrap_or(&crate_dir).join(dir)
}

/// The one craft-fonts face web builds embed (family, style).
const WEB_FONT: (&str, &str) = ("BIZ UDPGothic", "Regular");

/// `web-fonts.txt`'s text.
fn read_list() -> Result<String, String> {
    let path = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default()).join("web-fonts.txt");
    std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
}

struct WebFontEntries {
    generated: String,
    missing: Vec<String>,
    served_url_rewrites: Vec<(String, String)>,
}

/// One `WebFont { .. }` initialiser per `web-fonts.txt` line, from its craft-fonts manifest row, and
/// the listed faces the manifest lacks (an older craft-fonts checkout), which are left out.
fn web_font_entries(dir: &Path) -> Result<WebFontEntries, String> {
    let list = read_list()?;
    let manifest_path = dir.join("fonts/manifest.txt");
    // WEB_FONTS follows the manifest (URLs and hashes), on every target.
    println!("cargo::rerun-if-changed={}", manifest_path.display());
    let manifest = std::fs::read_to_string(&manifest_path).map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let rows: Vec<Vec<&str>> =
        manifest.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| l.split(" | ").map(str::trim).collect()).collect();
    let (mut out, mut missing, mut served_url_rewrites) = (String::new(), Vec::new(), Vec::new());
    for e in web_fonts::parse_list(&list)? {
        let Some(row) = rows.iter().find(|r| r.first() == Some(&e.family) && r.get(1) == Some(&e.style)) else {
            missing.push(format!("{} {}", e.family, e.style));
            continue;
        };
        let (Some(file), Some(scripts), Some(sha)) = (row.get(2), row.get(3), row.get(6)) else {
            return Err(format!("malformed manifest row for {} {}", e.family, e.style));
        };
        let integrity = web_fonts::sri(sha).ok_or_else(|| format!("bad sha256 for {} {}", e.family, e.style))?;
        let scripts: Vec<String> = scripts.split(',').map(|s| format!("{:?}", s.trim())).collect();
        if e.interface {
            served_url_rewrites.push((web_fonts::interface_url(file), web_fonts::url(sha, file)));
        }
        let _ = writeln!(
            out,
            "    WebFont {{ family: {:?}, style: {:?}, startup: {}, demand: {}, interface: {}, scripts: &[{}], url: {:?}, integrity: {:?} }},",
            e.family,
            e.style,
            e.startup,
            e.demand,
            e.interface,
            scripts.join(", "),
            web_fonts::url(sha, file),
            integrity,
        );
    }
    Ok(WebFontEntries { generated: out, missing, served_url_rewrites })
}
