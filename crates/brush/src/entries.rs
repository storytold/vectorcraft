//! Writes the entries of a stored brush library again after an edit. What this version can't read of
//! them stays: whole entries, such as a brush of a type that a later version has, and fields, at any
//! depth of an entry, that its brush doesn't have.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Map, Value};
use vectorcraft_doc::{BlendPairMatches, Document, lost};

use crate::{Brush, DOC_KEY, SEED_NAMES, parse_library_with_slots, stored_form};

/// The names in the entries of `doc`'s stored brush library, those of the entries that can't be read as
/// brushes included. A brush that joins the library takes none of them, since a version that can read
/// such an entry would find two brushes of one name.
pub fn stored_names(doc: &Document) -> impl Iterator<Item = &str> {
    doc.unknown.get(DOC_KEY).and_then(Value::as_array).into_iter().flatten().filter_map(|entry| entry.get("name")?.as_str())
}

/// What an edit made of a stored brush that has another name or other art afterward
/// ([`crate::store_from`]).
#[derive(Clone, Copy, Debug)]
pub struct MadeFrom<'a> {
    /// The name that the library listed the stored brush under.
    pub stored: &'a str,
    /// The name of the brush in the library after the edit.
    pub name: &'a str,
    /// The fields of the entry ([`Brush::art_fields`]) where the edit put other art in place of the
    /// stored brush's. That art is not the same art after an edit, also when the two are equal.
    pub new_art: &'a [&'a str],
}

/// The stored brush that a brush of the library comes from.
#[derive(Clone, Copy)]
struct Source<'a> {
    /// Its place among the stored brushes.
    at: usize,
    /// Whether the brush is a copy of it, and not that brush itself.
    copied: bool,
    /// [`MadeFrom::new_art`].
    new_art: &'a [&'a str],
}

/// Where each brush of `lib` comes from among `was`, the stored brushes: from the one that `made_from`
/// tells for its name, else from the one of its name. `None` for a new brush.
fn sources<'a>(was: &[Brush], lib: &[Brush], made_from: &[MadeFrom<'a>]) -> Vec<Option<Source<'a>>> {
    let places: HashMap<&str, usize> = was.iter().enumerate().map(|(i, b)| (b.name.as_str(), i)).collect();
    let names: HashSet<&str> = lib.iter().map(|b| b.name.as_str()).collect();
    let made_from: HashMap<&str, &MadeFrom<'a>> = made_from.iter().map(|made| (made.name, made)).collect();
    let mut taken = HashSet::new();
    let source = |b: &Brush| {
        let made = made_from.get(b.name.as_str());
        let original = made.map(|made| made.stored).filter(|stored| *stored != b.name);
        let at = *places.get(original.unwrap_or(&b.name))?;
        // The library still has the brush that a copy was made of. Of several brushes with one name,
        // the first is the stored one and the others are new.
        let copied = original.is_some_and(|name| names.contains(name)) || !taken.insert(at);
        (!copied || original.is_some()).then_some(Source { at, copied, new_art: made.map_or(&[][..], |made| made.new_art) })
    };
    lib.iter().map(source).collect()
}

/// The entries of `doc`'s stored brush library written again for `lib`, the brushes that it has after an
/// edit, in their order, and what [`SEED_NAMES`] holds after the edit.
///
/// A brush keeps the entry of the stored brush that it was, with what changed ([`update_entry`]). That is
/// the one of its name, as [`crate::parse_library`] numbers a name that repeats, unless `made_from` tells
/// another. A copy starts from the entry of its original. Art that the edit put in place of the stored
/// art keeps nothing of it.
///
/// An entry that can't be read as a brush stays, after as many of the brushes that stay as it followed
/// before.
///
/// The seed names of the brushes and unread entries that stay are kept, under the names that they have after
/// the edit. They are `None`, for no change, when `doc` stores no library or no seed names.
pub(crate) fn rewritten(doc: &Document, lib: &[Brush], made_from: &[MadeFrom<'_>]) -> (Vec<Value>, Option<Map<String, Value>>) {
    let stored = doc.unknown.get(DOC_KEY);
    let entries = stored.and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    // What the brushes lose while they are read was counted when the document was opened.
    let ((was, slots), _) = lost::counting(|| stored.map(parse_library_with_slots).unwrap_or_default());
    let sources = sources(&was, lib, made_from);
    let mut stays = vec![false; was.len()];
    for source in sources.iter().flatten().filter(|source| !source.copied) {
        stays[source.at] = true;
    }

    // The entries that can't be read, each with the number of brushes before it that stay.
    let (mut before, mut unread) = (0, vec![]);
    let mut read = slots.iter().zip(stays).peekable();
    for (slot, entry) in entries.iter().enumerate() {
        match read.next_if(|(at, _)| **at == slot) {
            Some((_, stays)) => before += usize::from(stays),
            None => unread.push((before, entry)),
        }
    }

    let record = stored.and(doc.unknown.get(SEED_NAMES)).and_then(Value::as_object).map(|record| seed_names(record, &was, lib, &sources, &unread));
    let mut unread = unread.into_iter().peekable();
    let mut out = Vec::with_capacity(lib.len() + unread.len());
    let mut stayed = 0;
    for (brush, source) in lib.iter().zip(sources) {
        while let Some((_, entry)) = unread.next_if(|(before, _)| *before <= stayed) {
            out.push(entry.clone());
        }
        out.push(source.map_or_else(|| stored_form(brush), |source| listed_entry(&entries[slots[source.at]], &was[source.at], brush, source)));
        stayed += usize::from(source.is_some_and(|source| !source.copied));
    }
    out.extend(unread.map(|(_, entry)| entry.clone()));
    (out, record)
}

/// The seed names in `record` of the brushes of `lib`, by their names there, and of the `unread` entries. A brush that
/// is new or a copy has none.
fn seed_names(
    record: &Map<String, Value>,
    was: &[Brush],
    lib: &[Brush],
    sources: &[Option<Source<'_>>],
    unread: &[(usize, &Value)],
) -> Map<String, Value> {
    let brushes = lib.iter().zip(sources).filter_map(|(brush, source)| {
        let source = source.filter(|source| !source.copied)?;
        Some((brush.name.clone(), record.get(&was[source.at].name)?.clone()))
    });
    let unread = unread.iter().filter_map(|(_, entry)| {
        let name = entry.get("name")?.as_str()?;
        Some((name.to_owned(), record.get(name)?.clone()))
    });
    brushes.chain(unread).collect()
}

/// A copy of `entry`, which `was` was read from, for the brush `now` of the library, which comes from it
/// as `source` tells. Its name is the one that the library lists it under: the number that a repeated
/// name gets depends on the brushes before it, which an edit can move or delete.
fn listed_entry(entry: &Value, was: &Brush, now: &Brush, source: Source<'_>) -> Value {
    let mut entry = entry.clone();
    // Other art finds nothing to keep where the entry has only what the brush has of the art before.
    for (field, art) in was.art_fields().into_iter().filter(|(field, _)| source.new_art.contains(field)) {
        if let Some(stored) = entry.get_mut(field) {
            *stored = serde_json::to_value(art).unwrap_or_default();
        }
    }
    write_kind(&mut entry, was, now, source.copied);
    set_name(&mut entry, now.name.as_str().into());
    entry
}

fn set_name(entry: &mut Value, name: Value) {
    if let Some(fields) = entry.as_object_mut() {
        fields.insert("name".into(), name);
    }
}

/// Writes what `now` has other than `was` into `entry`, which `was` was read from, except for its name.
/// `copied` tells that the objects in the art of `now` are copies of those of `was`, which can have
/// other ids and settings.
fn write_kind(entry: &mut Value, was: &Brush, now: &Brush, copied: bool) {
    if was.kind != now.kind {
        let base = serde_json::to_value(was).unwrap_or_default();
        let new = stored_form(now);
        *entry = read_as_new(merged(entry, &base, new.clone(), copied), new);
    }
}

/// Writes `now`, the brush `was` after an edit, into `entry`, the stored entry that `was` was read from.
/// The entry keeps the fields that the brush doesn't have, at every depth ([`merged`]), and stays as it
/// is when the brush didn't change. It also keeps its name unless the edit renamed the brush: `was` and
/// `now` can have the name that the library lists, which is numbered when the name of the entry repeats.
pub fn update_entry(entry: &mut Value, was: &Brush, now: &Brush) {
    update_entry_inner(entry, was, now, false);
}

/// [`update_entry`] for `now`, the brush `was` with the same art under other ids, as
/// [`Document::reid`] and [`Document::number_mounted_art`] give them. Each object keeps the fields of
/// the one at its place, also when it lost a setting with its id, such as what a connector is attached
/// to or the matched points of a blend.
pub fn update_entry_with_copy(entry: &mut Value, was: &Brush, now: &Brush) {
    update_entry_inner(entry, was, now, true);
}

fn update_entry_inner(entry: &mut Value, was: &Brush, now: &Brush, copied: bool) {
    let name = entry.get("name").filter(|_| was.name == now.name).cloned();
    write_kind(entry, was, now, copied);
    set_name(entry, name.unwrap_or_else(|| now.name.as_str().into()));
}

/// `merged`, which has the fields of `new` and those kept beside them, changed so that it reads as the brush
/// that `new` does, apart from the name. What an entry keeps can read as something else after the edit: a
/// value that could not be used before, or one that depends on another value. Those parts are corrected
/// ([`correct_read_parts`]). `new` alone when that is not enough.
pub(crate) fn read_as_new(mut merged: Value, new: Value) -> Value {
    if merged == new {
        return new;
    }
    let read = |entry: &Value| lost::counting(|| Brush::from_json(entry.clone()).ok()).0;
    let brush = read(&new);
    let found = read(&merged);
    let same_kind = |found: &Option<Brush>| found.as_ref().map(|b| &b.kind) == brush.as_ref().map(|b| &b.kind);
    if !same_kind(&found) {
        correct_read_parts(&mut merged, &new, &serde_json::to_value(found).unwrap_or_default());
        if !same_kind(&read(&merged)) {
            return new;
        }
    }
    merged
}

/// Gives the parts of `merged` that are read as something else than `new` has the values of `new`. `read` is
/// the brush that `merged` is read as. The other parts stay as they are.
fn correct_read_parts(merged: &mut Value, new: &Value, read: &Value) {
    if new == read {
        return;
    }
    match (merged, new, read) {
        (Value::Object(merged), Value::Object(new), Value::Object(read)) => {
            merged.retain(|key, _| new.contains_key(key) || !read.contains_key(key));
            for (key, new) in new {
                let read = read.get(key);
                if read == Some(new) {
                    continue;
                }
                match (merged.get_mut(key), read) {
                    (Some(value), Some(read)) => correct_read_parts(value, new, read),
                    _ => {
                        merged.insert(key.clone(), new.clone());
                    }
                }
            }
        }
        (Value::Array(merged), Value::Array(new), Value::Array(read)) if merged.len() == new.len() && merged.len() == read.len() => {
            for ((value, new), read) in merged.iter_mut().zip(new).zip(read) {
                correct_read_parts(value, new, read);
            }
        }
        (merged, new, _) => *merged = new.clone(),
    }
}

/// The field of an object's automatic layer name, and the older name of that field. An object that has
/// both can't be read.
const LAYER_NAME: [&str; 2] = ["auto_layer_name", "eps_page_layer"];

/// The fields that tell what an object in an entry is.
const IDENTITY: [&str; 3] = ["id", "kind", "type"];

/// `new`, a part of an entry as it is written after an edit, with what `raw`, that part of the stored
/// entry, has and `base` doesn't: the part as it was read from `raw` and written before the edit. A part
/// that the edit did not change stays as it is in `raw`.
///
/// An object keeps the fields of `raw` that `base` leaves out, and loses those that `base` has and `new`
/// leaves out. When its [`IDENTITY`] changed it is another object, which keeps nothing. In a copy, as
/// `copied` tells, each object is the one at its place, whatever its id. An object of the art that gets
/// another kind under its id, as a symbol instance that is expanded does, keeps its own fields and loses
/// those of the kind that it had.
fn merged(raw: &Value, base: &Value, new: Value, copied: bool) -> Value {
    if base == &new {
        return raw.clone();
    }
    let changed = |key: &str| match (base.get(key), new.get(key)) {
        (Some(was), Some(now)) => was != now && !was.is_object() && !now.is_object(),
        _ => false,
    };
    let other = !copied && IDENTITY.into_iter().any(changed);
    match (raw, new) {
        (Value::Object(raw), Value::Object(new)) if !other => {
            let [layer_name, older] = LAYER_NAME;
            let named = base.get(layer_name).is_some() || new.contains_key(layer_name);
            let unread = |key: &str| base.get(key).is_none() && !(named && key == older);
            let kept = raw.iter().filter(|(key, _)| unread(key) && !new.contains_key(*key));
            let mut fields: Map<String, Value> = kept.map(|(key, value)| (key.clone(), value.clone())).collect();
            for (key, value) in new {
                let value = match raw.get(&key) {
                    Some(raw) => merged(raw, base.get(&key).unwrap_or(&Value::Null), value, copied),
                    None => value,
                };
                fields.insert(key, value);
            }
            Value::Object(fields)
        }
        (Value::Array(raw), Value::Array(new)) => {
            let base = base.as_array().map_or(&[][..], Vec::as_slice);
            Value::Array(merged_items(raw, base, new, copied))
        }
        (_, new) => new,
    }
}

/// [`merged`] for the items of a list. An item of `new` comes from the one with its `id`, since an edit
/// can take out items before it. An item without an id, in a copy, or with an id that several items have
/// or that is new to the list, comes from the one at its place ([`place_before`]).
fn merged_items(raw: &[Value], base: &[Value], new: Vec<Value>, copied: bool) -> Vec<Value> {
    let id = |item: &Value| item.get("id")?.as_u64();
    // `None` for an id that several items have.
    let places = |items: &[Value]| {
        let mut places: HashMap<u64, Option<usize>> = HashMap::new();
        for (i, id) in items.iter().enumerate().filter_map(|(i, item)| Some((i, id(item)?))) {
            places.entry(id).and_modify(|place| *place = None).or_insert(Some(i));
        }
        places
    };
    let [raw_places, base_places] = [raw, base].map(places);
    let by_id = |item: &Value| {
        let id = id(item).filter(|_| !copied)?;
        Some(((*raw_places.get(&id)?)?, (*base_places.get(&id)?)?))
    };
    // The places in `raw` of the items that `base` was read from, when there are as many of them.
    let read: Vec<usize> = if raw.len() == base.len() { (0..raw.len()).collect() } else { read_matches(raw) };
    let place = place_before(base, &new);
    let by_place = |i: usize| place(i).filter(|_| read.len() == base.len()).and_then(|at| Some((*read.get(at)?, at)));
    let sources: Vec<_> = new.iter().enumerate().map(|(i, item)| by_id(item).or_else(|| by_place(i))).collect();
    let merge = |(item, source): (Value, Option<(usize, usize)>)| match source {
        Some((raw_at, base_at)) => merged(&raw[raw_at], &base[base_at], item, copied),
        None => item,
    };
    new.into_iter().zip(sources).map(merge).collect()
}

/// The places in `raw` of the items that can be read as the matched points of two keys of a blend. Theirs is the one
/// list in the art of a brush that is read without the items that can't be.
fn read_matches(raw: &[Value]) -> Vec<usize> {
    raw.iter().enumerate().filter(|(_, item)| BlendPairMatches::deserialize(*item).is_ok()).map(|(i, _)| i).collect()
}

/// The place in `base` of the item at each place of `new`. It is the same one when the lists are equally
/// long. When they are not, only the items at the start and at the end that did not change have one.
fn place_before(base: &[Value], new: &[Value]) -> impl Fn(usize) -> Option<usize> + use<> {
    let (had, has) = (base.len(), new.len());
    let start = if had == has { has } else { base.iter().zip(new).take_while(|(a, b)| a == b).count() };
    let end = base[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    move |i| if i < start { Some(i) } else { (i + end >= has).then(|| i + had - has) }
}
