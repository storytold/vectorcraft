//! Type › Composite Fonts…: the document's composite fonts ([`vectorcraft_doc::CompositeFont`]),
//! which set each class of character (Kanji, Kana, Punctuation, Symbols, Roman, Numerals) in a
//! font of its own, and the characters of each custom character set in the set's font. Type names
//! a composite font as its family, and the font menus list them first. The font database holds the
//! active document's composite fonts ([`sync`]); a file exported here carries them to another
//! document.
//!
//! Behavior reference (public documentation):
//! <https://help.adobe.com/archive/en_US/illustrator/cs3/illustrator_cs3_help.pdf#page=347>,
//! custom character sets:
//! <https://web.archive.org/web/20220911143322/https://helpx.adobe.com/pdf/cs6/illustrator_reference.pdf#page=348>.

use serde_json::{Map, Value, json};
use vectorcraft_doc::text::{COMPOSITE_FONTS_MAX, COMPOSITE_NAME_MAX, CUSTOM_CHARS_MAX, CUSTOM_SETS_MAX};
use vectorcraft_doc::{CharClass, CompositeFont, CompositePart, CompositeParts, CustomCharSet, Document};
pub(super) use vectorcraft_flatten::families::{CompositeImport, node_families, plan_import};
use vectorcraft_text::FontDb;

use super::fileio::{read_file_head, write_data_file};
use super::textstyles::each_text_mut;
use super::typecmd::refresh_bounds;
use super::{CommandSpec, Result, Session, bad, cmd, has_doc, switch_or, text_param};

/// The extension of the files Export writes and Import reads.
pub const EXTS: &[&str] = &["vccomposite"];

/// The id of the export command.
const EXPORT: &str = "type.compositeFonts.export";

/// The largest file Import reads, in bytes.
pub const MAX_FILE_BYTES: usize = 4 << 20;

/// The keys a part may give.
const PART_KEYS: [&str; 7] = ["font", "style", "size", "baseline", "hScale", "vScale", "scaleAtCenter"];

/// The keys a custom character set may give: its name and characters, then its part's values
/// (a set is never scaled at the center).
const SET_KEYS: [&str; 8] = ["name", "characters", "font", "style", "size", "baseline", "hScale", "vScale"];

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "type.compositeFonts.list",
            "Composite Fonts",
            [],
            None,
            "{} the active document's composite fonts → {fonts: [{name, parts: {kanji, kana, punctuation, symbols, roman, numerals: {font, style, size: % of the type size, baseline: % of the type size (positive raises), hScale: %, vScale: %, scaleAtCenter?: bool}}, custom?: [{name, characters, font, style, size, baseline, hScale, vScale}]}]}",
            has_doc,
            list
        ),
        cmd!(
            "type.compositeFonts.set",
            "Composite Fonts…",
            ["Type"],
            None,
            "{fonts: [{name, parts: {kanji: {font, style?: \"Regular\", size?: % 10..400 = 100, baseline?: % -100..100 = 0}, kana?, punctuation?, symbols?, roman?, numerals?: {font, style?, size?, baseline?, hScale?, vScale?: % 10..400 = 100, scaleAtCenter?: bool = false}}, custom?: [{name, characters?: string = \"\", font?, style?, size?, baseline?, hScale?, vScale?}]}]} replace the active document's composite fonts (Type › Composite Fonts…'s OK), as one undo step, none when nothing changes. A composite font sets each class of character in its part's font: kanji (the base: ideographs, full-width letters and digits and anything no other class takes), kana (hiragana and katakana, both widths), punctuation (East Asian and full-width punctuation, quotes and dashes), symbols (arrows, math, shapes and other symbols), roman (half-width letters, their punctuation and spaces) and numerals (the digits 0 to 9); a part left out is the kanji part. size and baseline are percent of the type's size, hScale and vScale scale kana, roman and numerals only, and scaleAtCenter (kana only) scales them from the em box's center instead of the baseline. custom lists custom character sets: each sets the characters it lists in its own font, style, size, baseline and scales (values left out are the kanji part's), ahead of their class; a character two sets list is set by the later one. A set's name is trimmed and unique in the font in any case; its characters are each listed once, at most 8192, none a control character or past U+FFFF; at most 64 sets. Names are trimmed, unique in any case, at most 255 characters, and may not name an installed font, except a name the document's composite fonts already have (type naming it is set in the composite font); a part's font may not be a composite font; at most 256. Type set in a composite font names it as its family (text.setStyle {font: name}), and the font menus list composite fonts first. A font taken out stays named by its type, which then shows as missing, or is set in the installed font of that name → {fonts}",
            has_doc,
            set
        ),
        cmd!(
            query "type.compositeFonts.export",
            "Export Composite Fonts",
            [],
            None,
            "{path?: .vccomposite file, names?: [name] (default: all), fonts?: [{name, parts}] (as type.compositeFonts.set takes them)} write the active document's composite fonts (all, or those named, any case), or the fonts given, to a file type.compositeFonts.import reads (a file over 4 MB is refused); without path the file's text comes back as data → {path, count} | {data, count}",
            has_doc,
            export
        ),
        cmd!(
            "type.compositeFonts.import",
            "Import Composite Fonts",
            [],
            None,
            "{path: .vccomposite file | data: its text | dataBase64: its bytes (at most 4 MB), apply?: bool = true} read the composite fonts a file holds (type.compositeFonts.export writes them); with apply they join the active document's, a font of the same name (any case) replaced, as one undo step, none when nothing changes; apply false only reads them → {fonts, imported: [name]}",
            has_doc,
            import
        ),
    ]
}

/// Register the active document's composite fonts in the font database, and remove the ones the
/// other open documents (or an earlier active document) defined. Run after each command and when
/// another document takes the front, so an undo, a revert, an opened or closed file or a document
/// switch draws type in the active document's own composite fonts, and type naming one it does
/// not define shows as missing. The lowercased names of the composite fonts added, changed or
/// removed.
pub(crate) fn sync(s: &mut Session) -> Vec<String> {
    let db = FontDb::global();
    let mut names = Vec::new();
    let mut changed = Vec::new();
    for f in s.active().map(|d| d.doc.composite_fonts.to_vec()).unwrap_or_default() {
        let name = f.name.to_lowercase();
        if db.set_composite_font(&f) {
            changed.push(name.clone());
        }
        names.push(name);
    }
    let others = s.docs.iter().flat_map(|d| d.doc.composite_fonts.iter().map(|f| f.name.to_lowercase()));
    let stale: Vec<String> = s.composite_names.iter().cloned().chain(others).filter(|n| !names.contains(n)).collect();
    for gone in stale {
        if db.remove_composite_font(&gone) {
            changed.push(gone);
        }
    }
    s.composite_names_registered.extend(names.iter().chain(&changed).cloned());
    s.composite_names = names;
    changed
}

/// Make the active document's composite fonts the only ones of `db` in use on this thread until the
/// guard drops, for a command that lists fonts: the process-wide database also holds those that
/// other sessions of the process registered.
pub(crate) fn lend_active<'a>(s: &Session, db: &'a FontDb) -> vectorcraft_text::LentCompositeFonts<'a> {
    db.lend_document_composite_fonts(s.active().map_or(&[][..], |d| &d.doc.composite_fonts[..]))
}

/// The own name of the family that `font`, any name of a family, gives ([`FontDb::stored_family`]), and
/// whether `font` names a composite font. `None` when the font isn't available. A composite font can have the
/// own name of an installed family, so a command that sets type in a family takes its name from
/// `family_to_set` in `crates/engine/src/cmd/fonts.rs`.
pub fn named_family(db: &FontDb, font: &str, style: &str) -> Option<(String, bool)> {
    // test-lint: allow stored-family the name is given with whether it is a composite font's
    Some((db.stored_family(font, style)?, db.composite_font(font).is_some()))
}

/// Whether a composite font of `d` has the name of the installed family `family`: type of `d` that names the
/// family is set in the composite font, which hides the installed one.
pub fn hides_family(d: &Document, family: &str) -> bool {
    CompositeFont::named(&d.composite_fonts, family).is_some()
}

/// What is said of the installed family `family` that a composite font of the document hides
/// ([`hides_family`]).
pub fn hidden_family_text(family: &str) -> String {
    format!("`{family}` is also the name of a composite font of the document, which hides that font")
}

/// The lowercased names of the composite fonts the open documents define, the font database holds
/// and the session has registered before: the names type may have been laid out in.
pub(crate) fn names_in_use(s: &Session) -> std::collections::HashSet<String> {
    let defined = s.docs.iter().flat_map(|d| d.doc.composite_fonts.iter().map(|f| f.name.to_lowercase()));
    let held = FontDb::global().composite_font_names().into_iter().map(|n| n.to_lowercase());
    defined.chain(held).chain(s.composite_names_registered.iter().cloned()).collect()
}

/// Leave out a file's unusable composite fonts before registering and measuring its type. One named
/// like a font installed here stays: the document's type keeps drawing in it, and a save keeps it.
pub(crate) fn filter_loaded(doc: &mut vectorcraft_doc::Document) {
    if let Some(kept) = CompositeFont::usable(&doc.composite_fonts) {
        *doc.composite_fonts = kept;
    }
}

/// What opening a file says when its composite fonts have the names of fonts installed here, before
/// their names.
pub(crate) const INSTALLED_NAMES_NOTE: &str =
    "type in these composite fonts draws in the document's own, not in the installed fonts of the same names";

/// The most names [`installed_names_note`] lists.
const INSTALLED_NAMES_MAX: usize = 64;

/// The note for the composite fonts of `doc` that are named like an installed font, if any is
/// ([`INSTALLED_NAMES_NOTE`]).
pub(crate) fn installed_names_note(doc: &Document) -> Option<String> {
    let db = FontDb::global();
    let usable = CompositeFont::usable(&doc.composite_fonts);
    let fonts = usable.as_deref().unwrap_or(&doc.composite_fonts);
    let names: Vec<&str> = fonts.iter().map(|f| f.name.as_str()).filter(|name| db.has_installed_family(name)).take(INSTALLED_NAMES_MAX).collect();
    (!names.is_empty()).then(|| format!("{INSTALLED_NAMES_NOTE}: {}", names.join(", ")))
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({ "fonts": *s.doc()?.doc.composite_fonts }))
}

/// Composite font `v` from command parameters or a file: its name trimmed, each part left out a
/// copy of the Kanji part, and keys or values a part can't take refused.
fn parse_font(v: &Value, c: &str) -> Result<CompositeFont> {
    let o = v.as_object().ok_or_else(|| bad(c, "each font must be {name, parts}"))?;
    if let Some(k) = o.keys().find(|k| !["name", "parts", "custom"].contains(&k.as_str())) {
        return Err(bad(c, format!("unknown key `{k}`; a font takes name, parts and custom")));
    }
    let raw = o.get("name").and_then(Value::as_str).ok_or_else(|| bad(c, "each font needs a name"))?;
    let name = CompositeFont::clean_name(raw)
        .ok_or_else(|| bad(c, format!("`{raw}` can't name a composite font (1 to {COMPOSITE_NAME_MAX} characters, no control characters)")))?;
    let parts = o.get("parts").and_then(Value::as_object).ok_or_else(|| bad(c, format!("`{name}`: parts must be an object")))?;
    if let Some(k) = parts.keys().find(|k| !CharClass::ALL.iter().any(|c| c.key() == k.as_str())) {
        return Err(bad(c, format!("`{name}`: unknown class `{k}`; the classes are kanji, kana, punctuation, symbols, roman and numerals")));
    }
    let part = |class: CharClass| -> Result<Option<CompositePart>> {
        let Some(p) = parts.get(class.key()) else { return Ok(None) };
        let po = p.as_object().ok_or_else(|| bad(c, format!("`{name}`: {} must be an object", class.key())))?;
        if let Some(k) = po.keys().find(|k| !PART_KEYS.contains(&k.as_str())) {
            return Err(bad(c, format!("`{name}`: unknown key `{k}` in {}", class.key())));
        }
        serde_json::from_value(p.clone()).map(Some).map_err(|e| bad(c, format!("`{name}`: {}: {e}", class.key())))
    };
    let kanji = part(CharClass::Kanji)?.ok_or_else(|| bad(c, format!("`{name}`: give the kanji part")))?;
    let custom = match o.get("custom") {
        None => Vec::new(),
        Some(Value::Array(sets)) => {
            if sets.len() > CUSTOM_SETS_MAX {
                return Err(bad(c, format!("`{name}`: a composite font keeps at most {CUSTOM_SETS_MAX} character sets")));
            }
            sets.iter().map(|s| parse_set(s, &name, &kanji, c)).collect::<Result<Vec<_>>>()?
        }
        Some(_) => return Err(bad(c, format!("`{name}`: custom must be a list of character sets"))),
    };
    let mut f = CompositeFont { name: name.clone(), parts: CompositeParts::all(kanji), custom };
    for class in CharClass::ALL.into_iter().skip(1) {
        if let Some(p) = part(class)? {
            *f.parts.get_mut(class) = p;
        }
    }
    f.check().map_err(|e| bad(c, format!("`{}`: {e}", f.name)))?;
    Ok(f)
}

/// Custom character set `v` of composite font `font` from command parameters or a file: its name
/// trimmed, the part values it leaves out those of `kanji`, and keys or values it can't take
/// refused. [`CompositeFont::check`] checks its characters and values.
fn parse_set(v: &Value, font: &str, kanji: &CompositePart, c: &str) -> Result<CustomCharSet> {
    let o = v.as_object().ok_or_else(|| bad(c, format!("`{font}`: each character set must be {{name, characters, font…}}")))?;
    if let Some(k) = o.keys().find(|k| !SET_KEYS.contains(&k.as_str())) {
        return Err(bad(c, format!("`{font}`: unknown key `{k}` in a character set")));
    }
    let raw = o.get("name").and_then(Value::as_str).ok_or_else(|| bad(c, format!("`{font}`: each character set needs a name")))?;
    let name = CompositeFont::clean_name(raw)
        .ok_or_else(|| bad(c, format!("`{raw}` can't name a character set (1 to {COMPOSITE_NAME_MAX} characters, no control characters)")))?;
    let characters = match o.get("characters") {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(bad(c, format!("`{font}`: `{name}`: characters must be a string"))),
    };
    // Checked here as well as by `check`, so a huge list is refused before it is copied again.
    if characters.chars().nth(CUSTOM_CHARS_MAX).is_some() {
        return Err(bad(c, format!("`{font}`: `{name}`: a character set keeps at most {CUSTOM_CHARS_MAX} characters")));
    }
    let mut part = serde_json::to_value(kanji).map_err(|e| bad(c, e.to_string()))?;
    if let Some(p) = part.as_object_mut() {
        for k in &SET_KEYS[2..] {
            if let Some(given) = o.get(*k) {
                p.insert(k.to_string(), given.clone());
            }
        }
    }
    let part: CompositePart = serde_json::from_value(part).map_err(|e| bad(c, format!("`{font}`: `{name}`: {e}")))?;
    Ok(CustomCharSet { name, characters, part })
}

/// Error when an installed font has the name `name` (in any case), which a new composite font can't
/// take.
pub fn check_not_installed(name: &str, c: &str) -> Result<()> {
    if FontDb::global().has_installed_family(name) {
        return Err(bad(c, format!("`{name}` is the name of an installed font")));
    }
    Ok(())
}

/// Error unless `fonts` can stand together in a document that has the composite fonts `have`: names
/// unique in any case, none naming an installed font unless a font of `have` has that name (in any
/// case), no part set in a font of `fonts` or `have`, and at most [`COMPOSITE_FONTS_MAX`].
pub(crate) fn check_set(fonts: &[CompositeFont], have: &[CompositeFont], c: &str) -> Result<()> {
    if fonts.len() > COMPOSITE_FONTS_MAX {
        return Err(bad(c, format!("a document keeps at most {COMPOSITE_FONTS_MAX} composite fonts")));
    }
    let mut names = std::collections::HashSet::new();
    for f in fonts {
        if !names.insert(f.name.to_lowercase()) {
            return Err(bad(c, format!("two composite fonts are named `{}`", f.name)));
        }
        if CompositeFont::named(have, &f.name).is_none() {
            check_not_installed(&f.name, c)?;
        }
    }
    for f in fonts {
        let classes = CharClass::ALL.into_iter().map(|class| (class.key(), &f.parts.get(class).font));
        for (part, font) in classes.chain(f.custom.iter().map(|s| (s.name.as_str(), &s.part.font))) {
            if names.contains(&font.to_lowercase()) || CompositeFont::named(have, font).is_some() {
                return Err(bad(c, format!("`{}`: {} is set in `{font}`, a composite font", f.name, part)));
            }
        }
    }
    Ok(())
}

/// Make `after` the active document's composite fonts, as one undo step named `label` (none when
/// they are what it has). The font database forgets the ones taken out, and type set in a font
/// that changed is measured again.
fn replace(s: &mut Session, label: &str, after: Vec<CompositeFont>) -> Result<()> {
    let before = s.doc()?.doc.composite_fonts.to_vec();
    if before == after {
        return Ok(());
    }
    let changed = register(s, &before, &after);
    let r = s.edit(label, |d, _| set_fonts(d, &after, &changed));
    sync(s);
    r
}

/// Before an edit makes `after` the active document's composite fonts (it has `before`), register
/// them in the font database and forget the ones taken out → the lowercased names of the fonts that
/// change, for [`set_fonts`]. Run [`sync`] after the edit, whether it was made or not.
pub(crate) fn register(s: &mut Session, before: &[CompositeFont], after: &[CompositeFont]) -> Vec<String> {
    let changed: Vec<String> =
        before.iter().filter(|b| !after.contains(b)).chain(after.iter().filter(|a| !before.contains(a))).map(|f| f.name.to_lowercase()).collect();
    // A refused or panicked edit leaves the document without the new fonts: `sync` forgets a name
    // listed here that the document doesn't define.
    s.composite_names.extend(after.iter().map(|f| f.name.to_lowercase()));
    let db = FontDb::global();
    for f in before {
        if !after.iter().any(|a| CompositeFont::same_name(&a.name, &f.name)) {
            db.remove_composite_font(&f.name);
        }
    }
    for f in after {
        db.set_composite_font(f);
    }
    changed
}

/// Make `after` the composite fonts of `d`, and measure the type set in a font of `changed` again.
pub(crate) fn set_fonts(d: &mut vectorcraft_doc::Document, after: &[CompositeFont], changed: &[String]) -> Result<()> {
    *d.composite_fonts = after.to_vec();
    each_text_mut(d, &mut |t| {
        if t.runs.iter().any(|r| changed.contains(&r.style.font_family.to_lowercase())) {
            refresh_bounds(t);
        }
        Ok(())
    })
}

/// Put `f` in `fonts` in place of the composite font of its name, or add it, as Import Composite
/// Fonts adds a font.
pub(crate) fn put_font(fonts: &mut Vec<CompositeFont>, f: &CompositeFont) {
    match fonts.iter_mut().find(|a| CompositeFont::same_name(&a.name, &f.name)) {
        Some(a) => *a = f.clone(),
        None => fonts.push(f.clone()),
    }
}

fn set(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.compositeFonts.set";
    let list = p.get("fonts").and_then(Value::as_array).ok_or_else(|| bad(C, "give fonts: [{name, parts}…]"))?;
    let fonts = list.iter().map(|v| parse_font(v, C)).collect::<Result<Vec<_>>>()?;
    check_set(&fonts, &s.doc()?.doc.composite_fonts, C)?;
    replace(s, "Composite Fonts", fonts.clone())?;
    Ok(json!({ "fonts": fonts }))
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = EXPORT;
    let path = text_param(p, "path", C)?;
    if path.is_some_and(|p| p.trim().is_empty()) {
        return Err(bad(C, "path is empty"));
    }
    let all = match p.get("fonts") {
        None | Some(Value::Null) => s.doc()?.doc.composite_fonts.to_vec(),
        Some(Value::Array(list)) => {
            let fonts = list.iter().map(|v| parse_font(v, C)).collect::<Result<Vec<_>>>()?;
            check_set(&fonts, &s.doc()?.doc.composite_fonts, C)?;
            fonts
        }
        Some(_) => return Err(bad(C, "fonts must be a list of composite fonts")),
    };
    let fonts = match p.get("names") {
        None | Some(Value::Null) => all,
        Some(Value::Array(names)) => {
            let mut out = Vec::with_capacity(names.len());
            for n in names {
                let n = n.as_str().ok_or_else(|| bad(C, "names must be strings"))?;
                let f = all
                    .iter()
                    .find(|f| CompositeFont::same_name(&f.name, n.trim()))
                    .ok_or_else(|| bad(C, format!("no composite font named `{n}`")))?;
                if !out.contains(f) {
                    out.push(f.clone());
                }
            }
            out
        }
        Some(_) => return Err(bad(C, "names must be a list of names")),
    };
    if fonts.is_empty() {
        return Err(bad(C, "no composite fonts to export"));
    }
    let bytes = file_bytes(&fonts)?;
    match path {
        Some(path) => {
            write_data_file(s, path, &bytes, C)?;
            Ok(json!({ "path": path, "count": fonts.len() }))
        }
        // The bytes are UTF-8 JSON text, so the lossy conversion changes nothing.
        None => Ok(json!({ "data": String::from_utf8_lossy(&bytes), "count": fonts.len() })),
    }
}

/// The bytes of an export file holding `fonts`: what [`import`] reads. Refused when they would make a
/// file larger than Import reads.
pub fn file_bytes(fonts: &[CompositeFont]) -> Result<Vec<u8>> {
    let mut file = Map::new();
    file.insert("compositeFonts".into(), json!(fonts));
    let text = serde_json::to_string_pretty(&file).map_err(|e| bad(EXPORT, e.to_string()))?;
    if text.len() > MAX_FILE_BYTES {
        return Err(bad(EXPORT, "the composite fonts make a file larger than 4 MB, which Import can't read; export fewer of them"));
    }
    Ok(text.into_bytes())
}

/// The composite fonts in the bytes of an exported file.
fn read_fonts(bytes: &[u8], c: &str) -> Result<Vec<CompositeFont>> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| bad(c, format!("not a composite fonts file: {e}")))?;
    let list = v.get("compositeFonts").and_then(Value::as_array).ok_or_else(|| bad(c, "not a composite fonts file: no compositeFonts list"))?;
    if list.len() > COMPOSITE_FONTS_MAX {
        return Err(bad(c, format!("the file holds more than {COMPOSITE_FONTS_MAX} composite fonts")));
    }
    list.iter().map(|f| parse_font(f, c)).collect()
}

fn import(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.compositeFonts.import";
    let apply = switch_or(p, "apply", true, C)?;
    let given = (text_param(p, "path", C)?, text_param(p, "data", C)?, text_param(p, "dataBase64", C)?);
    let too_large = || bad(C, "the file is larger than 4 MB");
    let bytes = match given {
        (Some(path), None, None) if !path.trim().is_empty() => read_file_head(path, MAX_FILE_BYTES + 1)?,
        (None, Some(text), None) => {
            if text.len() > MAX_FILE_BYTES {
                return Err(too_large());
            }
            text.as_bytes().to_vec()
        }
        (None, None, Some(b64)) => {
            if b64.len() > MAX_FILE_BYTES / 3 * 4 + 4 {
                return Err(too_large());
            }
            vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(C, "dataBase64 is not base64"))?
        }
        _ => return Err(bad(C, "give one of path, data or dataBase64")),
    };
    if bytes.len() > MAX_FILE_BYTES {
        return Err(too_large());
    }
    let fonts = read_fonts(&bytes, C)?;
    if fonts.is_empty() {
        return Err(bad(C, "the file holds no composite fonts"));
    }
    let mut names = std::collections::HashSet::new();
    if let Some(f) = fonts.iter().find(|f| !names.insert(f.name.to_lowercase())) {
        return Err(bad(C, format!("the file holds two composite fonts named `{}`", f.name)));
    }
    if apply {
        let before = s.doc()?.doc.composite_fonts.to_vec();
        let mut after = before.clone();
        for f in &fonts {
            put_font(&mut after, f);
        }
        check_set(&after, &before, C)?;
        replace(s, "Import Composite Fonts", after)?;
    } else {
        check_set(&fonts, &s.doc()?.doc.composite_fonts, C)?;
    }
    let imported: Vec<&str> = fonts.iter().map(|f| f.name.as_str()).collect();
    Ok(json!({ "fonts": fonts, "imported": imported }))
}

#[cfg(test)]
mod tests;
