//! The list form of `document.importFontOutlines`: one drawing with glyphs of several fonts.

use super::{
    CMD, Contents, Font, FontGlyph, MAX_IMPORT_BYTES, MAX_IMPORT_GLYPHS, MAX_IMPORT_SOURCES, Selection, assemble, check_character, face_index,
    glyph_names, limitations, read_contents,
};
use crate::cmd::bad;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use vectorcraft_doc::Document;

/// The fields that give the contents of a font.
const INPUT: [&str; 3] = ["path", "name", "dataBase64"];

/// The field that takes the contents of an earlier entry instead.
const SAME_FILE: &str = "sameFileAs";

/// The drawing that `fields` describe, what it leaves out, and the files and folders it was read from.
pub(super) fn import(fields: &Map<String, Value>) -> crate::Result<(Document, Vec<String>, Vec<String>)> {
    if fields.keys().any(|key| !matches!(key.as_str(), "sources" | "characters" | "glyphs")) {
        return Err(bad(CMD, "Give the font options in the entries of sources."));
    }
    let entries: Vec<&Map<String, Value>> = fields
        .get("sources")
        .and_then(Value::as_array)
        .filter(|entries| (1..=MAX_IMPORT_SOURCES).contains(&entries.len()))
        .and_then(|entries| entries.iter().map(Value::as_object).collect())
        .ok_or_else(|| bad(CMD, "Supply a list of 1 to 64 fonts in sources."))?;
    let known = |key: &str| INPUT.contains(&key) || matches!(key, SAME_FILE | "faceIndex" | "sha256" | "characters" | "glyphs");
    if entries.iter().any(|entry| entry.keys().any(|key| !known(key))) {
        return Err(bad(CMD, "Unknown font import option."));
    }
    let listed = Wanted::read(fields)?;
    let own = entries.iter().map(|entry| Wanted::read(entry)).collect::<crate::Result<Vec<_>>>()?;
    let files = files(&entries)?;
    let contents = read_all(&entries, &files)?;
    let fonts = entries.iter().zip(&files).zip(&contents).map(|((entry, file), contents)| {
        let index = face_index(entry)?;
        Font::new(contents, index).map_err(|error| named(file, &error))
    });
    let fonts = fonts.collect::<crate::Result<Vec<_>>>()?;

    let (own_characters, own_names): (Vec<_>, Vec<_>) = own.into_iter().map(|own| (own.characters, own.names)).unzip();
    let draws = |font: usize, ch: &char| fonts[font].draws(&FontGlyph::Character(*ch));
    let characters = assign(listed.characters, own_characters, draws, "No font in the list has an outline for this character.");
    let draws = |font: usize, name: &String| fonts[font].draws(&FontGlyph::Named(name.clone()));
    let names = assign(listed.names, own_names, draws, "No font in the list has a glyph of this name.");
    let (characters, names) = (characters.map_err(|error| bad(CMD, error))?, names.map_err(|error| bad(CMD, error))?);
    if !(1..=MAX_IMPORT_GLYPHS).contains(&(characters.len() + names.len())) {
        return Err(bad(CMD, "Choose 1 to 256 characters and named glyphs to import."));
    }
    let order: Vec<usize> = characters.iter().map(|(font, _)| *font).chain(names.iter().map(|(font, _)| *font)).collect();
    let mut chosen: BTreeMap<usize, Selection> = BTreeMap::new();
    for (font, ch) in characters {
        chosen.entry(font).or_default().characters.push(ch);
    }
    for (font, name) in names {
        chosen.entry(font).or_default().names.push(name);
    }
    let chosen: Vec<_> = chosen.into_iter().map(|(font, selection)| (font, &fonts[font], selection)).collect();
    let doc = assemble(&chosen, &order).map_err(|(font, error)| match font {
        Some(font) => named(files[font], &error),
        None => bad(CMD, error),
    })?;
    let mut paths: Vec<String> = Vec::new();
    for path in chosen.iter().filter_map(|(font, ..)| files[*font].get("path").and_then(Value::as_str)) {
        if !paths.iter().any(|other| other == path) {
            paths.push(path.to_owned());
        }
    }
    Ok((doc, limitations(chosen.iter().map(|(_, font, selection)| (*font, selection.characters.as_str()))), paths))
}

/// The characters and glyph names that an object asks for.
#[derive(Default)]
struct Wanted {
    characters: Vec<char>,
    names: Vec<String>,
}

impl Wanted {
    fn read(fields: &Map<String, Value>) -> crate::Result<Self> {
        let characters = fields.get("characters").map_or(Some(""), Value::as_str);
        let characters: Vec<char> =
            characters.ok_or_else(|| bad(CMD, "Supply the characters as text."))?.chars().take(MAX_IMPORT_GLYPHS + 1).collect();
        let names = glyph_names(fields)?;
        if characters.len() + names.len() > MAX_IMPORT_GLYPHS {
            return Err(bad(CMD, "Choose 1 to 256 characters and named glyphs to import."));
        }
        let mut seen = std::collections::BTreeSet::new();
        for &ch in &characters {
            check_character(ch, !seen.insert(ch)).map_err(|error| bad(CMD, error))?;
        }
        Ok(Self { characters, names })
    }
}

/// The entry that gives the file of each entry: itself, or the earlier one it names.
fn files<'a>(entries: &[&'a Map<String, Value>]) -> crate::Result<Vec<&'a Map<String, Value>>> {
    let mut files: Vec<&Map<String, Value>> = Vec::with_capacity(entries.len());
    for entry in entries {
        let file = match entry.get(SAME_FILE) {
            None => *entry,
            Some(_) if INPUT.iter().any(|key| entry.contains_key(*key)) => {
                return Err(bad(CMD, "Give a font its own file or sameFileAs, not both."));
            }
            Some(index) => {
                let earlier = index.as_u64().and_then(|index| usize::try_from(index).ok()).and_then(|index| files.get(index).copied());
                earlier.ok_or_else(|| bad(CMD, "Give the index of an earlier font in sameFileAs."))?
            }
        };
        files.push(file);
    }
    Ok(files)
}

/// The contents of each entry, whose file is in `files`. Entries with the same file or data share them.
fn read_all(entries: &[&Map<String, Value>], files: &[&Map<String, Value>]) -> crate::Result<Vec<Arc<Contents>>> {
    let mut all: Vec<Arc<Contents>> = Vec::with_capacity(entries.len());
    let mut total = 0_usize;
    for (index, (entry, file)) in entries.iter().zip(files).enumerate() {
        let same = files[..index].iter().position(|other| INPUT.iter().all(|key| other.get(*key) == file.get(*key)));
        let contents = match same.and_then(|index| all.get(index)) {
            Some(contents) => contents.clone(),
            None => {
                let contents = read_contents(file).map_err(|error| named(file, &message(error)))?;
                total = total.saturating_add(contents.size);
                if total > MAX_IMPORT_BYTES {
                    return Err(bad(CMD, "Import fewer fonts. Their files are larger than 256 MiB together."));
                }
                Arc::new(contents)
            }
        };
        if let Some(hash) = entry.get("sha256") {
            let hash = hash.as_str().ok_or_else(|| bad(CMD, "Supply each font's SHA-256 as text."))?;
            if hash != contents.sha256() {
                return Err(named(file, "The selected font changed. Choose it again."));
            }
        }
        all.push(contents);
    }
    Ok(all)
}

/// The text of `error` without the name of the command.
fn message(error: crate::EngineError) -> String {
    match error {
        crate::EngineError::BadParams { msg, .. } => msg,
        error => error.to_string(),
    }
}

/// `error` with the file that it is about.
fn named(entry: &Map<String, Value>, error: &str) -> crate::EngineError {
    let name = match entry.get("path").and_then(Value::as_str) {
        Some(path) => std::path::Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or(path),
        None => entry.get("name").and_then(Value::as_str).unwrap_or_default(),
    };
    let separator = if error.contains('\n') { ", " } else { "\n" };
    bad(CMD, format!("{error}{separator}{name}"))
}

/// The font that gives each wanted glyph, in import order: those of `listed`, then the others of `own`. A glyph in `own`
/// comes from the font that asks for it, and any other from the first font that `has` it.
fn assign<K: Clone + Ord + ToString>(
    listed: Vec<K>,
    own: Vec<Vec<K>>,
    has: impl Fn(usize, &K) -> bool,
    missing: &str,
) -> Result<Vec<(usize, K)>, String> {
    let fonts = own.len();
    let mut fixed: BTreeMap<K, usize> = BTreeMap::new();
    let mut rest = Vec::new();
    for (font, keys) in own.into_iter().enumerate() {
        for key in keys {
            if fixed.insert(key.clone(), font).is_some() {
                return Err(format!("Import each glyph from one font.\n{}", key.to_string()));
            }
            rest.push((font, key));
        }
    }
    let mut assigned = Vec::new();
    for key in listed {
        let font = match fixed.remove(&key) {
            Some(font) => font,
            None => (0..fonts).find(|&font| has(font, &key)).ok_or_else(|| format!("{missing}\n{}", key.to_string()))?,
        };
        assigned.push((font, key));
    }
    assigned.extend(rest.into_iter().filter(|(_, key)| fixed.contains_key(key)));
    Ok(assigned)
}
