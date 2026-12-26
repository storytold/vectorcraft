//! Bake the contributor credits into the binary as static Rust tables. Nothing is read at run time.
//!
//! - contributors/contributors.json: commit stats per GitHub username, with a mark for whose
//!   people.toml entry is verified.
//! - contributors/people.toml: the names people chose for themselves. A name is used only when the
//!   JSON says the entry was verified (`people_entry`).
//!
//! A missing or malformed file gives empty tables (or no names) and a warning.
//!
//! Also compress the interface language catalogs, `src/i18n/*.tsv`, with Brotli into `OUT_DIR/i18n/`,
//! and write `i18n_catalogs.rs`, the table `src/i18n.rs` unpacks each one from when its language is
//! first needed. A catalog that can't be
//! read or is larger than [`MAX_CATALOG_BYTES`] stops the build.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use serde_json::Value;

/// The largest catalog embedded, in bytes; `src/i18n.rs` unpacks no more than this.
const MAX_CATALOG_BYTES: usize = 8 << 20;

fn main() {
    let kit = cursor_kit_dir();
    cursor_icons(kit.as_deref());
    cursor_map(kit.as_deref());
    if let Err(e) = pack_catalogs() {
        println!("cargo::error=packing the interface language catalogs: {e}");
    }
    credits();
}

/// Compress each `src/i18n/<code>.tsv` to `OUT_DIR/i18n/<code>.tsv.br` and list them, by code, in
/// `OUT_DIR/i18n_catalogs.rs` as `CATALOGS: &[(code, compressed text, text length in bytes, name)]`.
/// The name is the language's name in itself from the catalog's `@id language.name` row, so the
/// Preferences dropdown needs no catalog unpacked; it is `""` when `language_name` cannot embed it.
fn pack_catalogs() -> Result<(), String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/i18n");
    println!("cargo::rerun-if-changed={}", src.display());
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?);
    let packed = out.join("i18n");
    std::fs::create_dir_all(&packed).map_err(|e| format!("{}: {e}", packed.display()))?;
    let mut codes = Vec::new();
    for entry in std::fs::read_dir(&src).map_err(|e| format!("{}: {e}", src.display()))? {
        let path = entry.map_err(|e| format!("{}: {e}", src.display()))?.path();
        if let (Some(code), Some("tsv")) = (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|s| s.to_str())) {
            codes.push(code.to_string());
        }
    }
    codes.sort();
    let mut table = String::from("const CATALOGS: &[(&str, &[u8], usize, &str)] = &[\n");
    for code in codes {
        let path = src.join(format!("{code}.tsv"));
        println!("cargo::rerun-if-changed={}", path.display());
        let text = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if text.len() > MAX_CATALOG_BYTES {
            return Err(format!("{} is {} bytes, over the {MAX_CATALOG_BYTES}-byte limit", path.display(), text.len()));
        }
        let mut compressed = Vec::new();
        {
            // Quality 9, a 4 MiB window.
            let mut encoder = brotli::CompressorWriter::new(&mut compressed, 4096, 9, 22);
            encoder.write_all(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        let file = packed.join(format!("{code}.tsv.br"));
        if std::fs::read(&file).ok().as_deref() != Some(compressed.as_slice()) {
            std::fs::write(&file, &compressed).map_err(|e| format!("{}: {e}", file.display()))?;
        }
        let name = language_name(&text);
        let _ = writeln!(table, "    ({code:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/i18n/{code}.tsv.br\")), {}, {name:?}),", text.len());
    }
    table.push_str("];\n");
    let file = out.join("i18n_catalogs.rs");
    if std::fs::read_to_string(&file).is_ok_and(|old| old == table) {
        return Ok(());
    }
    std::fs::write(&file, table).map_err(|e| format!("{}: {e}", file.display()))
}

/// The translation of a catalog's first `@id language.name` row, or `""` when there is none, the
/// catalog is not UTF-8, or the translation is empty or holds a tab, a `\` escape, a control
/// character or U+FEFF (left for `craft-i18n` to read from the catalog).
fn language_name(text: &[u8]) -> String {
    let text = std::str::from_utf8(text).unwrap_or("");
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .find_map(|line| line.strip_prefix("@id\tlanguage.name\t"))
        .filter(|name| !name.is_empty() && !name.chars().any(|c| c == '\t' || c == '\\' || c.is_control() || c == '\u{feff}'))
        .unwrap_or_default()
        .to_owned()
}

/// The cursor kit directory `VECTORCRAFT_CURSOR_KIT` names, when the build should embed a proposed
/// kit instead of `assets/cursors`: a folder with `cursors/*.svg` and `map.toml` (such as
/// `target/cursor-kit`), relative paths taken from the repository root.
fn cursor_kit_dir() -> Option<std::path::PathBuf> {
    println!("cargo::rerun-if-env-changed=VECTORCRAFT_CURSOR_KIT");
    let value = std::env::var_os("VECTORCRAFT_CURSOR_KIT").filter(|value| !value.is_empty())?;
    let path = std::path::PathBuf::from(value);
    Some(if path.is_absolute() { path } else { std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(path) })
}

/// The cursor map `map.toml`: `assets/cursors/map.toml`, or the kit's map under
/// `VECTORCRAFT_CURSOR_KIT`, copied to `OUT_DIR/cursor_map.toml` for `cursors/map.rs`.
fn cursor_map(kit: Option<&Path>) {
    let source = match kit {
        Some(kit) => kit.join("map.toml"),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/cursors/map.toml"),
    };
    println!("cargo::rerun-if-changed={}", source.display());
    let bytes = match std::fs::read(&source) {
        Ok(bytes) => bytes,
        Err(e) => {
            println!("cargo::error={}: {e}", source.display());
            Vec::new()
        }
    };
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default()).join("cursor_map.toml");
    if std::fs::read(&out).ok().as_deref() == Some(bytes.as_slice()) {
        return;
    }
    if let Err(e) = std::fs::write(&out, &bytes) {
        println!("cargo::warning=writing {}: {e}", out.display());
    }
}

/// Drop a cursor SVG's baked white underlay. The app's painted-cursor service draws its own halo
/// around the icon silhouette, so the underlay would otherwise be painted as ink.
fn strip_cursor_underlay(svg: &str) -> Result<String, String> {
    const OPEN: &str = "<g class=\"cursor-underlay\"";
    let Some(start) = svg.find(OPEN) else { return Ok(svg.to_string()) };
    let open_end = svg[start..].find('>').map(|at| start + at + 1).ok_or("unterminated cursor underlay")?;
    let close = svg[open_end..].find("</g>").map(|at| open_end + at + 4).ok_or("unterminated cursor underlay group")?;
    Ok(format!("{}{}", &svg[..start], &svg[close..]))
}

/// The app's cursor icon set (`cursors::CURSOR_ICONS`): every `*.svg` in `assets/cursors`
/// becomes an icon named by its file stem, so dropping a polished file in registers it. With
/// `VECTORCRAFT_CURSOR_KIT`, the kit's `cursors/*.svg` are used instead, their baked underlay
/// stripped into `OUT_DIR/cursor_kit_icons` first. The generated table holds absolute paths: it
/// lands in `OUT_DIR`, whose spot in `target/` is not fixed.
fn cursor_icons(kit: Option<&Path>) {
    let out_dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default());
    let source = match kit {
        Some(kit) => kit.join("cursors"),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/cursors"),
    };
    println!("cargo::rerun-if-changed={}", source.display());
    let mut icons: Vec<String> = Vec::new();
    let entries = match std::fs::read_dir(&source) {
        Ok(entries) => entries,
        Err(e) => {
            println!("cargo::error={}: {e}", source.display());
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                println!("cargo::error={}: {e}", source.display());
                return;
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".svg") {
            icons.push(name);
        }
    }
    icons.sort();
    if icons.is_empty() {
        println!("cargo::error={}: no cursor SVGs", source.display());
        return;
    }
    let icon_dir = match kit {
        Some(_) => {
            let dir = out_dir.join("cursor_kit_icons");
            if let Err(e) = std::fs::create_dir_all(&dir) {
                println!("cargo::error=creating {}: {e}", dir.display());
                return;
            }
            for file in &icons {
                let text = match std::fs::read_to_string(source.join(file)) {
                    Ok(text) => text,
                    Err(e) => {
                        println!("cargo::error={}: {e}", source.join(file).display());
                        return;
                    }
                };
                let stripped = match strip_cursor_underlay(&text) {
                    Ok(stripped) => stripped,
                    Err(e) => {
                        println!("cargo::error={}: {e}", source.join(file).display());
                        return;
                    }
                };
                let path = dir.join(file);
                if std::fs::read_to_string(&path).ok().as_deref() != Some(stripped.as_str())
                    && let Err(e) = std::fs::write(&path, stripped)
                {
                    println!("cargo::error=writing {}: {e}", path.display());
                    return;
                }
            }
            dir
        }
        None => source,
    };
    let mut src = String::from("&[\n");
    for file in &icons {
        let _ = writeln!(src, "    ({:?}, include_bytes!({:?})),", file.trim_end_matches(".svg"), icon_dir.join(file).display().to_string());
    }
    src.push(']');
    let out = out_dir.join("cursor_icons.rs");
    if std::fs::read_to_string(&out).is_ok_and(|old| old == src) {
        return;
    }
    if let Err(e) = std::fs::write(&out, src) {
        println!("cargo::warning=writing {}: {e}", out.display());
    }
}

fn credits() {
    let dir = std::path::Path::new("../../contributors");
    let json = read(&dir.join("contributors.json"), "the About window shows no contributors", |t| {
        serde_json::from_str::<Value>(t).map_err(|e| e.to_string())
    })
    .unwrap_or(Value::Null);
    let people = read(&dir.join("people.toml"), "contributors are shown by username only", |t| t.parse::<toml::Table>().map_err(|e| e.to_string()))
        .unwrap_or_default();
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default()).join("credits.rs");
    let src = generate(&json, &people);
    // Unchanged output keeps its mtime, so the next build doesn't compile this crate again
    // (see crates/text/build.rs).
    if std::fs::read_to_string(&out).is_ok_and(|old| old == src) {
        return;
    }
    if let Err(e) = std::fs::write(&out, src) {
        println!("cargo::warning=writing {}: {e}", out.display());
    }
}

fn read<T>(path: &std::path::Path, fallback: &str, parse: impl Fn(&str) -> Result<T, String>) -> Option<T> {
    println!("cargo::rerun-if-changed={}", path.display());
    let r = std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| parse(&t));
    if let Err(e) = &r {
        println!("cargo::warning={}: {e}; {fallback}", path.display());
    }
    r.ok()
}

/// A non-empty string field of someone's people.toml entry, as a Rust `Option<&str>` literal.
fn name(v: Option<&str>) -> String {
    match v.map(str::trim).filter(|s| !s.is_empty()) {
        Some(x) => format!("Some({x:?})"),
        None => "None".into(),
    }
}

fn s(v: &Value, k: &str) -> String {
    format!("{:?}", v.get(k).and_then(Value::as_str).unwrap_or(""))
}

fn n(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn rows(json: &Value, k: &str) -> Vec<Value> {
    json.get(k).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn generate(json: &Value, people: &toml::Table) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "pub static TOTAL_COMMITS: u64 = {};", n(json, "commits"));
    let _ = writeln!(o, "pub static CONTRIBUTORS: &[Contributor] = &[");
    for c in rows(json, "contributors") {
        let login = c.get("login").and_then(Value::as_str).unwrap_or("");
        if login.is_empty() {
            continue;
        }
        // Names only from a verified, self-chosen people.toml entry.
        let entry = people.get("people").and_then(|p| p.get(login)).filter(|_| c.get("people_entry").and_then(Value::as_bool) == Some(true));
        let field = |k: &str| entry.and_then(|e| e.get(k)).and_then(toml::Value::as_str);
        let synced = entry.and_then(|e| e.get("sync_github_name")).and_then(toml::Value::as_bool) == Some(true);
        let display = field("display_name")
            .filter(|s| !s.trim().is_empty())
            .or_else(|| if synced { c.get("github_name").and_then(Value::as_str) } else { None });
        let _ = writeln!(
            o,
            "    Contributor {{ login: {login:?}, display_name: {}, real_name: {}, prs: {}, commits: {}, lines_added: {}, lines_deleted: {}, binary_added: {}, binary_deleted: {}, first_commit: {}, last_commit: {} }},",
            name(display),
            name(field("real_name")),
            n(&c, "prs"),
            n(&c, "commits"),
            n(&c, "lines_added"),
            n(&c, "lines_deleted"),
            n(&c, "binary_added"),
            n(&c, "binary_deleted"),
            s(&c, "first_commit"),
            s(&c, "last_commit"),
        );
    }
    let _ = writeln!(o, "];");
    let _ = writeln!(o, "pub static MODELS: &[Model] = &[");
    for m in rows(json, "models") {
        let _ = writeln!(
            o,
            "    Model {{ company: {}, model: {}, version: {}, commits: {}, lines_added: {}, lines_deleted: {} }},",
            s(&m, "company"),
            s(&m, "model"),
            s(&m, "version"),
            n(&m, "commits"),
            n(&m, "lines_added"),
            n(&m, "lines_deleted"),
        );
    }
    let _ = writeln!(o, "];");
    o
}
