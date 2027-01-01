//! The document's named Mojikumi sets and the paragraphs, styles, and graph labels that use them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::text::{KINSOKU_NAME_MAX, KINSOKU_SETS_MAX};
use vectorcraft_doc::{MojikumiSet, NodeKind, ParaStyle};
pub use vectorcraft_eps::mojikumi_file::MAX_FILE_BYTES;
use vectorcraft_eps::mojikumi_file::read_file;

use super::fileio::{read_file_head, write_data_file};
use super::textstyles::each_node_with_text_mut;
use super::typecmd::refresh_bounds;
use super::{CommandSpec, Result, Session, bad, cmd, has_doc, switch_or, text_param};

pub const SET: &str = "type.mojikumiSets.set";
const EXPORT: &str = "type.mojikumiSets.export";
pub const IMPORT: &str = "type.mojikumiSets.import";

/// The extension of the files Export writes and Import reads.
pub const EXTS: &[&str] = &["mjk"];

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "type.mojikumiSets.list", "Mojikumi Sets", [], None, "{} return the active document's custom Mojikumi sets → {sets}", has_doc, list),
        cmd!(
            "type.mojikumiSets.set",
            "Mojikumi Settings…",
            ["Type"],
            None,
            "{sets: [{name, from?: previous name, base, rules?: {previousClass: {nextClass: {minimum, desired, maximum, priority}}}}]} replace the active document's named sets in one Undo step. Spacing uses thousandths of an em. A renamed set updates its users, and a deleted set's users take its built-in base. Both names are compared in lowercase.`lineStart` is a previous class only and `lineEnd` a next class only; the rules do not apply to type on a path, nor `lineStart` to right-to-left paragraphs. → {sets}",
            has_doc,
            set
        ),
        cmd!(
            query "type.mojikumiSets.export",
            "Export Mojikumi Sets",
            [],
            None,
            "{path?: .mjk file, names?: [name] (default: all)} write the active document's custom Mojikumi sets (all, or those named, compared in lowercase) to an .mjk file of up to 256 sets and 4 MB. Without path the file's bytes come back as dataBase64. A pair without a rule is written with the space its set's base gives it. `warnings` lists changes to spacing and rules → {path, count, warnings} | {dataBase64, count, warnings}",
            has_doc,
            export
        ),
        cmd!(
            "type.mojikumiSets.import",
            "Import Mojikumi Sets",
            [],
            None,
            "{path: .mjk file | dataBase64: its bytes (at most 4 MB), apply?: bool = true} read the Mojikumi sets a file holds; with apply they join the active document's, as one undo step, none when nothing changes: a set whose name is taken by another one or by a built-in set gets a number after its name, and a set the document already has, also with such a number, is not added again. apply false only reads them, with the names they have in the file. `imported` names the sets added, and `warnings` lists what was left out → {sets, imported: [name], warnings}",
            has_doc,
            import
        ),
    ]
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({"sets": s.doc()?.doc.mojikumi_sets.as_slice()}))
}

/// Whether `key`, a name in lowercase, is a built-in set's.
fn names_preset(key: &str) -> bool {
    matches!(
        key,
        "none"
            | "lineendhalf"
            | "yakumonohankaku"
            | "gyomatsuyakumonohankaku"
            | "gyomatsuyakumonozenkaku"
            | "yakumonozenkaku"
            | "gyomatsuyakumonozenkakuorhankaku"
            | "tsumegumi"
            | "betagumi"
    )
}

/// The start of `name` that has at most `most` characters in lowercase, as [`set`] counts them.
fn name_start(name: &str, most: usize) -> &str {
    let mut count = 0;
    let end = name.char_indices().find(|(_, c)| {
        count += c.to_lowercase().count();
        count > most
    });
    name.get(..end.map_or(name.len(), |(at, _)| at)).unwrap_or(name).trim_end()
}

/// `name` as a set of a file takes it in a document: without control characters, trimmed and at most
/// 128 characters long, or a name of its own when nothing is left.
fn file_set_name(name: &str) -> String {
    let kept: String = name.chars().filter(|c| !c.is_control()).collect();
    let kept = name_start(kept.trim(), KINSOKU_NAME_MAX);
    if kept.is_empty() { "Mojikumi Set".into() } else { kept.into() }
}

/// What a number follows in the name of an imported set whose name is in use: `name`, with room for the number.
fn numbered_start(name: &str) -> &str {
    name_start(name, KINSOKU_NAME_MAX - 5)
}

/// Whether `own` has the same spacing as `set` and a numbered form of its name.
fn added_before(own: &MojikumiSet, set: &MojikumiSet) -> bool {
    let start = numbered_start(&set.name).to_lowercase();
    let number = own.name.to_lowercase().strip_prefix(&start).and_then(|rest| rest.strip_prefix(' ')).is_some_and(|n| n.parse::<u32>().is_ok());
    number && own.has_same_spacing(set)
}

fn renamed(set: &MojikumiSet, name: &str) -> MojikumiSet {
    let mut set = set.clone();
    name.clone_into(&mut set.name);
    set
}

/// Adds the sets of a file to `own` → the index in `own` of each. A set that `own` has already is not added again. A
/// set whose name another one, a built-in set or `reserved` (a name in lowercase) has gets the first free number after
/// its name.
pub fn add_file_sets(own: &mut Vec<MojikumiSet>, sets: &[MojikumiSet], reserved: impl Fn(&str) -> bool) -> Vec<usize> {
    let before = own.len();
    let mut places = Vec::with_capacity(sets.len());
    // The places in `own` of each name, in lowercase. A set added under a number is also at the name its file gives it,
    // so the same set later in the file finds it.
    let mut named: HashMap<String, Vec<usize>> = HashMap::new();
    for (at, other) in own.iter().enumerate() {
        named.entry(other.name.to_lowercase()).or_default().push(at);
    }
    for set in sets {
        let taken = |name: &str| {
            let key = name.to_lowercase();
            names_preset(&key) || reserved(&key) || named.contains_key(&key)
        };
        let renames = taken(&set.name);
        let same = |at: &usize| own.get(*at).is_some_and(|other| other.has_same_spacing(set));
        let there = named
            .get(&set.name.to_lowercase())
            .and_then(|places| places.iter().copied().find(same))
            .or_else(|| if renames { own.iter().take(before).position(|other| added_before(other, set)) } else { None });
        if let Some(at) = there {
            places.push(at);
            continue;
        }
        let start = numbered_start(&set.name);
        let numbered = || (2..).map(|number| format!("{start} {number}")).find(|name| !taken(name));
        let name = renames.then(numbered).flatten().unwrap_or_else(|| set.name.clone());
        places.push(own.len());
        named.entry(name.to_lowercase()).or_default().push(own.len());
        if renames {
            named.entry(set.name.to_lowercase()).or_default().push(own.len());
        }
        own.push(renamed(set, &name));
    }
    places
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    let path = text_param(p, "path", EXPORT)?;
    if path.is_some_and(|path| path.trim().is_empty()) {
        return Err(bad(EXPORT, "path is empty"));
    }
    let all = s.doc()?.doc.mojikumi_sets.as_slice();
    let sets = match p.get("names") {
        None | Some(Value::Null) => all.to_vec(),
        Some(Value::Array(names)) => {
            let mut picked: Vec<MojikumiSet> = Vec::with_capacity(names.len());
            for name in names {
                let name = name.as_str().ok_or_else(|| bad(EXPORT, "names must be strings"))?;
                let key = name.trim().to_lowercase();
                let set = all
                    .iter()
                    .find(|set| set.name.to_lowercase() == key)
                    .ok_or_else(|| bad(EXPORT, format!("no custom Mojikumi set named `{name}`")))?;
                if !picked.contains(set) {
                    picked.push(set.clone());
                }
            }
            picked
        }
        Some(_) => return Err(bad(EXPORT, "names must be a list of names")),
    };
    let (bytes, warnings) = file_bytes(&sets)?;
    match path {
        Some(path) => {
            write_data_file(s, path, &bytes, EXPORT)?;
            Ok(json!({ "path": path, "count": sets.len(), "warnings": warnings }))
        }
        None => Ok(json!({ "dataBase64": vectorcraft_format::base64_encode(&bytes), "count": sets.len(), "warnings": warnings })),
    }
}

/// The bytes of an `.mjk` file with `sets`, which [`import`] reads, and what the file can't tell apart.
pub fn file_bytes(sets: &[MojikumiSet]) -> Result<(Vec<u8>, Vec<String>)> {
    if sets.is_empty() {
        return Err(bad(EXPORT, "no Mojikumi sets to export"));
    }
    vectorcraft_eps::mojikumi_file::write_file(sets).map_err(|why| bad(EXPORT, why))
}

fn import(s: &mut Session, p: &Value) -> Result<Value> {
    let apply = switch_or(p, "apply", true, IMPORT)?;
    let bytes = match (text_param(p, "path", IMPORT)?, text_param(p, "dataBase64", IMPORT)?) {
        // One byte more than the reader takes, so it says that the file is too large.
        (Some(path), None) if !path.trim().is_empty() => read_file_head(path, MAX_FILE_BYTES + 1)?,
        (None, Some(text)) => {
            if text.len() > (MAX_FILE_BYTES + 1).div_ceil(3) * 4 {
                return Err(bad(IMPORT, "the file is larger than 4 MB"));
            }
            vectorcraft_format::base64_decode(text).ok_or_else(|| bad(IMPORT, "dataBase64 is not base64"))?
        }
        _ => return Err(bad(IMPORT, "give one of path or dataBase64")),
    };
    let mut file = read_file(&bytes).map_err(|why| bad(IMPORT, why))?;
    for set in &mut file.sets {
        set.name = file_set_name(&set.name);
    }
    let mut imported: Vec<String> = Vec::new();
    if apply {
        let mut after = s.doc()?.doc.mojikumi_sets.to_vec();
        let before = after.len();
        let places = add_file_sets(&mut after, &file.sets, |_| false);
        if after.len() > KINSOKU_SETS_MAX {
            return Err(bad(IMPORT, "a document can have up to 256 Mojikumi sets"));
        }
        file.sets = places.into_iter().filter_map(|at| after.get(at).cloned()).collect();
        imported.extend(after.iter().skip(before).map(|set| set.name.clone()));
        if !imported.is_empty() {
            s.edit("Import Mojikumi Sets", |doc, _| {
                *doc.mojikumi_sets = after;
                Ok(())
            })?;
        }
    }
    Ok(json!({ "sets": file.sets, "imported": imported, "warnings": file.warnings }))
}

fn set(s: &mut Session, params: &Value) -> Result<Value> {
    let sets = params.get("sets").and_then(Value::as_array).ok_or_else(|| bad(SET, "give the complete list of sets"))?;
    if sets.len() > vectorcraft_doc::text::KINSOKU_SETS_MAX {
        return Err(bad(SET, "a document can have up to 256 Mojikumi sets"));
    }
    let before = s.doc()?.doc.mojikumi_sets.as_slice();
    let mut updates: HashMap<String, Option<Arc<MojikumiSet>>> = before.iter().map(|set| (set.name.to_lowercase(), None)).collect();
    let mut names = HashSet::new();
    let mut sources = HashSet::new();
    let mut after = Vec::with_capacity(sets.len());
    for value in sets {
        let mut fields = value.as_object().cloned().ok_or_else(|| bad(SET, "each set must be an object"))?;
        let source = match fields.remove("from") {
            None => None,
            Some(Value::String(name)) if updates.contains_key(&name.trim().to_lowercase()) => Some(name.trim().to_lowercase()),
            Some(_) => return Err(bad(SET, "`from` must name an existing Mojikumi set")),
        };
        if let Some(key) = fields.keys().find(|key| !matches!(key.as_str(), "name" | "base" | "rules")) {
            return Err(bad(SET, format!("unknown set field `{key}`")));
        }
        let mut set: MojikumiSet = serde_json::from_value(Value::Object(fields)).map_err(|error| bad(SET, error.to_string()))?;
        if set.has_misplaced_line_edge() {
            return Err(bad(SET, "a rule can have `lineStart` only as its previous class and `lineEnd` only as its next class"));
        }
        set.name = set.name.trim().to_owned();
        let key = set.name.to_lowercase();
        if key.is_empty() || key.chars().count() > vectorcraft_doc::text::KINSOKU_NAME_MAX || key.chars().any(char::is_control) {
            return Err(bad(SET, "a Mojikumi set needs a name of 1 to 128 characters without control characters"));
        }
        // A document saved with a set of its own under a built-in set's name keeps it.
        if (names_preset(&key) && !updates.contains_key(&key)) || !names.insert(key.clone()) {
            return Err(bad(SET, format!("`{}` is already a Mojikumi set name", set.name)));
        }
        if let Some(source) = source.or_else(|| updates.contains_key(&key).then_some(key)) {
            if !sources.insert(source.clone()) {
                return Err(bad(SET, format!("more than one set replaces `{source}`")));
            }
            updates.insert(source, Some(Arc::new(set.clone())));
        }
        after.push(set);
    }
    if before == after.as_slice() && before.iter().all(|old| updates.get(&old.name.to_lowercase()).and_then(|value| value.as_deref()) == Some(old)) {
        return list(s, &Value::Null);
    }

    let fix = |paragraph: &mut ParaStyle| -> bool {
        let Some(old) = paragraph.mojikumi_set.as_ref() else { return false };
        let Some(change) = updates.get(&old.name.to_lowercase()) else { return false };
        if change.as_deref() == Some(old.as_ref()) {
            return false;
        }
        paragraph.mojikumi = change.as_ref().map_or(old.base, |new| new.base);
        paragraph.mojikumi_set = change.clone();
        true
    };
    s.edit("Mojikumi Settings", |doc, _| {
        *doc.mojikumi_sets = after;
        for style in doc.para_styles.iter_mut() {
            let Some(set) = style.attrs.get("mojikumi_set") else { continue };
            let Some(name) = set.get("name").and_then(Value::as_str) else { continue };
            if let Some(change) = updates.get(&name.to_lowercase()) {
                let base = change.as_ref().map(|new| json!(new.base)).or_else(|| set.get("base").cloned());
                if let Some(base) = base {
                    style.attrs.insert("mojikumi".into(), base);
                }
                style.attrs.insert("mojikumi_set".into(), json!(change));
            }
        }
        each_node_with_text_mut(doc, &mut |node| {
            if let Some(graph) = node.extras_if_any().and_then(|extras| extras.graph.as_deref_mut()) {
                for paragraph in super::kinsokusets::label_paras(&mut graph.label_styles) {
                    fix(paragraph);
                }
            }
            if let NodeKind::Text(text) = &mut node.kind {
                let mut changed = false;
                for paragraph in text.para_styles_mut() {
                    changed |= fix(paragraph);
                }
                if changed {
                    refresh_bounds(text);
                }
            }
            Ok(())
        })
    })?;
    list(s, &Value::Null)
}
