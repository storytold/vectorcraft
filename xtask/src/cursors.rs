//! `cargo xtask cursors`: does the cursor manifest (`crates/tools/src/cursors.toml`) cover every
//! `Cursor` value?
//!
//! The manifest check only warns: a cursor without an entry still shows in the app, it just isn't
//! listed for whoever draws the cursors. Development never stops for a missing entry.

use std::collections::BTreeSet;
use std::path::Path;

pub const ENUM_FILE: &str = "crates/tools/src/cursor.rs";
pub const MANIFEST: &str = "crates/tools/src/cursors.toml";
pub const MAP: &str = "assets/cursors/map.toml";
pub const ICONS: &str = "assets/cursors";

pub fn run(root: &Path) -> Result<(), String> {
    let read = |p: &str| std::fs::read_to_string(root.join(p)).map_err(|e| format!("{p}: {e}"));
    let (enum_src, manifest) = (read(ENUM_FILE)?, read(MANIFEST)?);
    let mut warnings = check(&enum_src, &manifest);
    let mut icons: Vec<String> = Vec::new();
    match std::fs::read_dir(root.join(ICONS)) {
        Ok(dir) => {
            for entry in dir.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(icon) = name.strip_suffix(".svg") {
                    icons.push(icon.to_string());
                }
            }
        }
        Err(e) => warnings.push(format!("{ICONS}: {e}")),
    }
    warnings.extend(check_map(&enum_src, &read(MAP)?, &icons));
    if warnings.is_empty() {
        println!("cursors: every Cursor has an entry in {MANIFEST}");
    }
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    Ok(())
}

/// Warnings for `[[cursor]]` rows of the art map (`map_src`, `MAP`): an id must name a `Cursor`
/// variation (`RotateToward` carries its octant), an icon row must set its `hotspot` or a
/// `pointer`, a pointer row needs its icon, badge and pointer names must exist, a hotspot must
/// lie in the 24-unit box, and a `cursor-*` icon must have its file under `ICONS` (the names
/// `icons` lists, without `.svg`).
pub fn check_map(enum_src: &str, map_src: &str, icons: &[String]) -> Vec<String> {
    const BADGES: &[&str] = &[
        "Add",
        "Subtract",
        "Intersect",
        "Copy",
        "NotAllowed",
        "Scissors",
        "Close",
        "Move",
        "Arrow",
        "Target",
        "Continue",
        "CountAdd",
        "CountMove",
        "CountDelete",
        "Corner",
    ];
    const POINTERS: &[&str] = &["Arrow", "Crosshair"];
    let ids = variants(enum_src);
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    for (at, e) in entries(map_src).iter().enumerate() {
        let at = at + 1;
        match &e.id {
            None => out.push(format!("{MAP}: row {at}: a [[cursor]] without an id")),
            Some(id) => {
                if !seen.insert(id.as_str()) {
                    out.push(format!("{MAP}: row {at}: {id} is listed twice"));
                }
                let known = ids.iter().any(|v| v.name == *id)
                    || id.strip_prefix("RotateToward").and_then(|o| o.parse::<u8>().ok()).is_some_and(|o| o < 8 && format!("RotateToward{o}") == *id);
                if !known {
                    out.push(format!("{MAP}: row {at}: {id} is not a Cursor variation"));
                }
            }
        }
        let has = |f: &str| e.fields.contains(f);
        if has("icon") && !has("hotspot") && !has("pointer") {
            out.push(format!("{MAP}: row {at}: {} has an icon but no hotspot or pointer", e.id.as_deref().unwrap_or("?")));
        }
        if has("pointer") && !has("icon") {
            out.push(format!("{MAP}: row {at}: {} has a pointer but no icon", e.id.as_deref().unwrap_or("?")));
        }
        if let Some(badge) = &e.badge
            && !BADGES.contains(&badge.as_str())
        {
            out.push(format!("{MAP}: row {at}: unknown badge {badge:?}"));
        }
        if let Some(pointer) = &e.pointer
            && !POINTERS.contains(&pointer.as_str())
        {
            out.push(format!("{MAP}: row {at}: unknown pointer {pointer:?}"));
        }
        if let Some(hotspot) = &e.hotspot {
            match pair(hotspot) {
                Some((x, y)) if (0.0..=24.0).contains(&x) && (0.0..=24.0).contains(&y) => {}
                _ => out.push(format!("{MAP}: row {at}: {} has a bad hotspot [{hotspot}]", e.id.as_deref().unwrap_or("?"))),
            }
        }
        if let Some(icon) = &e.icon
            && icon.starts_with("cursor-")
            && !icons.iter().any(|known| known == icon)
        {
            out.push(format!("{MAP}: row {at}: {icon} has no file in {ICONS}"));
        }
    }
    out
}

/// `value` as an `[x, y]` pair of finite numbers.
fn pair(value: &str) -> Option<(f32, f32)> {
    let inner = value.trim().strip_prefix('[')?.strip_suffix(']')?;
    let (x, y) = inner.split_once(',')?;
    let (x, y) = (x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?);
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

/// Warnings for `Cursor` variants in `enum_src` and `[[cursor]]` entries in `manifest` that don't
/// match, and for entries that repeat an id or lack a required field.
pub fn check(enum_src: &str, manifest: &str) -> Vec<String> {
    let variants = variants(enum_src);
    let entries = entries(manifest);
    let mut out = vec![];
    if variants.is_empty() {
        out.push(format!("no `pub enum Cursor` found in {ENUM_FILE}"));
    }
    let mut ids = BTreeSet::new();
    for e in &entries {
        let name = e.id.as_deref().unwrap_or("?");
        match &e.id {
            None => out.push(format!("{MANIFEST}:{}: a [[cursor]] without an id", e.line)),
            Some(id) if !ids.insert(id.as_str()) => out.push(format!("{MANIFEST}:{}: {id} is listed twice", e.line)),
            Some(id) if !variants.iter().any(|v| v.name == *id) => out.push(format!("{MANIFEST}:{}: {id} is not a Cursor value", e.line)),
            Some(_) => {}
        }
        for field in ["shown_when", "hotspot"] {
            if !e.fields.contains(field) {
                out.push(format!("{MANIFEST}:{}: {name} has no {field}", e.line));
            }
        }
    }
    for v in variants.iter().filter(|v| !ids.contains(v.name.as_str())) {
        out.push(format!("Cursor::{} has no entry in {MANIFEST} (see docs/development.md › Adding a cursor)", v.name));
    }
    out
}

/// A `Cursor` variant, by name (`RotateToward(u8)` is `RotateToward`).
pub struct Variant {
    pub name: String,
}

/// The variants of `pub enum Cursor` in `src`, in order.
pub fn variants(src: &str) -> Vec<Variant> {
    src.lines()
        .skip_while(|l| !l.starts_with("pub enum Cursor {"))
        .skip(1)
        .take_while(|l| !l.starts_with('}'))
        .map(str::trim)
        .filter(|l| l.starts_with(|c: char| c.is_ascii_uppercase()))
        .map(|l| Variant { name: l.chars().take_while(|c| c.is_ascii_alphanumeric()).collect() })
        .collect()
}

/// One `[[cursor]]` table: its first line (1-based), its `id`, the keys it sets, its `icon` value
/// if any, and whether designers draw it (`designer = false`: the operating system does).
pub struct Entry {
    line: usize,
    pub id: Option<String>,
    fields: BTreeSet<String>,
    pub icon: Option<String>,
    pub badge: Option<String>,
    pub pointer: Option<String>,
    pub hotspot: Option<String>,
    pub designer: bool,
}

/// The `[[cursor]]` tables of `manifest`, read line by line (keys at the start of a line).
pub fn entries(manifest: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = vec![];
    let mut in_cursor = false;
    for (i, raw) in manifest.lines().enumerate() {
        let line = raw.trim();
        if line.starts_with('[') && !line.starts_with("[\"") {
            in_cursor = line == "[[cursor]]";
            if in_cursor {
                out.push(Entry {
                    line: i + 1,
                    id: None,
                    fields: BTreeSet::new(),
                    icon: None,
                    badge: None,
                    pointer: None,
                    hotspot: None,
                    designer: true,
                });
            }
            continue;
        }
        let (Some(e), Some((key, value))) = (out.last_mut().filter(|_| in_cursor), raw.split_once('=')) else { continue };
        if raw.starts_with(char::is_whitespace) || key.trim().contains(' ') {
            continue;
        }
        let key = key.trim();
        let value = value.trim().trim_matches('"');
        match key {
            "id" => e.id = Some(value.to_string()),
            "icon" => e.icon = Some(value.to_string()),
            "badge" => e.badge = Some(value.to_string()),
            "pointer" => e.pointer = Some(value.to_string()),
            "hotspot" => e.hotspot = Some(value.to_string()),
            "designer" => e.designer = value != "false",
            _ => {}
        }
        e.fields.insert(key.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENUM: &str = "pub enum Cursor {\n    #[default]\n    Arrow,\n    /// Doc.\n    RotateToward(u8),\n    Pen,\n}\n";

    fn entry(id: &str) -> String {
        format!("[[cursor]]\nid = \"{id}\"\nshown_when = [\n    \"One.\",\n]\nhotspot = \"Tip.\"\n\n")
    }

    #[test]
    fn a_complete_manifest_has_no_warnings() {
        let m = [entry("Arrow"), entry("RotateToward"), entry("Pen"), "[[not_needed]]\nwhat = \"x\"\n".into()].concat();
        assert_eq!(check(ENUM, &m), Vec::<String>::new());
    }

    #[test]
    fn warns_about_missing_unknown_repeated_and_incomplete_entries() {
        let m = [entry("Arrow"), entry("Arrow"), entry("Gone"), "[[cursor]]\nid = \"Pen\"\n".into()].concat();
        let w = check(ENUM, &m).join("\n");
        assert!(w.contains("Arrow is listed twice"), "{w}");
        assert!(w.contains("Gone is not a Cursor value"), "{w}");
        assert!(w.contains("Pen has no shown_when") && w.contains("Pen has no hotspot"), "{w}");
        assert!(w.contains("Cursor::RotateToward has no entry"), "{w}");
    }

    #[test]
    fn check_map_warns_about_bad_ids_missing_files_and_missing_hotspots() {
        let map = concat!(
            "[[cursor]]\nid = \"Arrow\"\nicon = \"cursor-arrow\"\nhotspot = [4, 3]\n\n",
            "[[cursor]]\nid = \"RotateToward3\"\nicon = \"cursor-rotate-3\"\npointer = \"Arrow\"\n\n",
            "[[cursor]]\nid = \"Arrow\"\nicon = \"cursor-arrow\"\nhotspot = [4, 3]\n\n",
            "[[cursor]]\nid = \"Gone\"\nicon = \"cursor-gone\"\nhotspot = [1, 1]\n\n",
            "[[cursor]]\nid = \"Pen\"\nicon = \"cursor-pen\"\n\n",
            "[[cursor]]\nicon = \"x\"\n",
        );
        let icons = vec!["cursor-arrow".to_string(), "cursor-rotate-3".to_string(), "cursor-pen".to_string()];
        let w = check_map(ENUM, map, &icons).join("\n");
        assert!(!w.contains("row 1"), "{w}");
        assert!(!w.contains("row 2"), "{w}");
        assert!(w.contains("Arrow is listed twice"), "{w}");
        assert!(w.contains("Gone is not a Cursor variation"), "{w}");
        assert!(w.contains("cursor-gone has no file"), "{w}");
        assert!(w.contains("Pen has an icon but no hotspot or pointer"), "{w}");
        assert!(w.contains("a [[cursor]] without an id"), "{w}");
        let bad = "[[cursor]]\nid = \"Pen\"\npointer = \"Hand\"\n\n[[cursor]]\nid = \"Arrow\"\nicon = \"x\"\nhotspot = [30, 2]\nbadge = \"Nope\"\n";
        let w = check_map(ENUM, bad, &[]).join("\n");
        assert!(w.contains("has a pointer but no icon"), "{w}");
        assert!(w.contains("unknown pointer"), "{w}");
        assert!(w.contains("has a bad hotspot"), "{w}");
        assert!(w.contains("unknown badge"), "{w}");
    }

    #[test]
    fn reads_variants_in_order_and_entries_with_their_designer_flags() {
        let v: Vec<String> = variants(ENUM).into_iter().map(|v| v.name).collect();
        assert_eq!(v, ["Arrow", "RotateToward", "Pen"]);
        let m = format!("app = \"TestCraft\"\n\n{}[[cursor]]\nid = \"Pen\"\ndesigner = false\n", entry("Arrow"));
        let e: Vec<(Option<String>, bool)> = entries(&m).into_iter().map(|e| (e.id, e.designer)).collect();
        assert_eq!(e, [(Some("Arrow".into()), true), (Some("Pen".into()), false)]);
    }
}
