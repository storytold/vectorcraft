//! The art of the stored brushes (a scatter or art brush's art, a pattern brush's tiles) as stored
//! art of the document ([`Document::mounted_art`]): set on the document while a command looks it up
//! by id or changes it, then written back into the library entries whose art changed. The Links
//! panel finds the images and placed documents in that art this way. A command that goes through
//! the art without ids reads its roots ([`StoredArt::roots`]) and changes them
//! ([`StoredArt::edit`]), as the font commands do for the type in it.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeKind};

use crate::{Brush, BrushKind, DOC_KEY, update_entry, update_entry_with_copy};

/// A projection of the art in a document's stored brush library: the brushes whose art holds images
/// or placed documents ([`StoredArt::read`]), or graphs too ([`StoredArt::read_with_graphs`]), those
/// whose art holds type ([`StoredArt::read_with_type`]) or other objects that the caller looks for
/// ([`StoredArt::read_holding`]), or all of them ([`StoredArt::read_all`]).
#[derive(Default)]
pub struct StoredArt {
    entries: Vec<Entry>,
    /// How many entries the stored library had when it was read.
    read_entries: usize,
}

/// A library entry included in the art projection.
struct Entry {
    /// Its index in the stored library.
    slot: usize,
    /// The entry as it was read.
    raw: Value,
    brush: Brush,
    /// The brush's art ([`Brush::art`]), each root with the `owner` the Links panel names for it.
    art: Vec<(Arc<Node>, Value)>,
    /// The brush's art with the ids that [`StoredArt::mount`] gave it, or `None` before.
    numbered: Option<Vec<Arc<Node>>>,
}

impl Entry {
    /// The brush with `art` in place of its own.
    fn with_art(&self, art: Vec<Arc<Node>>) -> Brush {
        let mut brush = self.brush.clone();
        for (slot, art) in brush.art_mut().into_iter().zip(art) {
            *slot = Arc::unwrap_or_clone(art);
        }
        brush
    }
}

/// What names each root of [`Brush::art`] among the brush's art: a pattern brush's tile, in the
/// same order; nothing for the one root of a scatter or art brush.
fn tiles(b: &Brush) -> Vec<Option<&'static str>> {
    match &b.kind {
        BrushKind::Pattern(p) => std::iter::once(Some("side"))
            .chain(
                [
                    (p.outer_corner.is_some(), "outerCorner"),
                    (p.inner_corner.is_some(), "innerCorner"),
                    (p.start.is_some(), "start"),
                    (p.end.is_some(), "end"),
                ]
                .into_iter()
                .filter(|(held, _)| *held)
                .map(|(_, tile)| Some(tile)),
            )
            .collect(),
        _ => vec![None],
    }
}

/// Whether `n` or its subtree, opacity-mask art included, holds an image or a placed document.
pub(crate) fn holds_files(n: &Node) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| found |= matches!(c.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_)));
    found
}

/// Whether `n` or its subtree, opacity-mask art included, holds a graph.
fn holds_graph(n: &Node) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| found |= c.extras().graph.is_some());
    found
}

/// Whether `n` or its subtree, opacity-mask art included, holds type.
fn holds_type(n: &Node) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| found |= matches!(c.kind, NodeKind::Text(_)));
    found
}

/// Whether `stored`, a stored brush library or a part of one, holds an object written as type.
fn writes_type(stored: &Value) -> bool {
    match stored {
        Value::Object(fields) => fields.get("type").and_then(Value::as_str) == Some("text") || fields.values().any(writes_type),
        Value::Array(items) => items.iter().any(writes_type),
        _ => false,
    }
}

/// Whether an object in `stored`, a stored brush library or a part of one, is written with `field`.
fn writes_field(stored: &Value, field: &str) -> bool {
    match stored {
        Value::Object(fields) => fields.contains_key(field) || fields.values().any(|value| writes_field(value, field)),
        Value::Array(items) => items.iter().any(|item| writes_field(item, field)),
        _ => false,
    }
}

impl StoredArt {
    /// The brushes of `doc`'s stored library whose art holds an image or a placed document (opacity
    /// masks included). An entry that does not read as a brush is left out, and so is left as it
    /// is. A root's owner is
    /// `{kind: "brush", name, index, tile?}`, with the name and index the brush has in the library as
    /// the Brushes panel lists it ([`crate::library`], a repeated name numbered).
    pub fn read(doc: &Document) -> Self {
        Self::read_where(doc, holds_files)
    }

    /// All recognized stored brush art, including brushes without images or placed documents.
    /// Uses the same entry matching and preservation as [`Self::read`]. Mount with
    /// [`Self::mount_as_stored`] when ids must remain unchanged.
    pub fn read_all(doc: &Document) -> Self {
        Self::read_where(doc, |_| true)
    }

    /// [`Self::read`] with the brushes whose art holds a graph too, for a save, which looks for the
    /// designs that the document's graphs name.
    pub fn read_with_graphs(doc: &Document) -> Self {
        Self::read_where(doc, |n| holds_files(n) || holds_graph(n))
    }

    /// [`Self::read`] for the brushes whose art holds type (opacity masks included), such as the font
    /// commands look through. No brush is read from a library that holds no type.
    pub fn read_with_type(doc: &Document) -> Self {
        if !doc.unknown.get(DOC_KEY).is_some_and(writes_type) {
            return Self::default();
        }
        Self::read_where(doc, holds_type)
    }

    /// [`Self::read`] for the brushes with an object in their art (opacity masks included) that `wanted`
    /// holds for, such as a graph. Each such object is written with the field `field`, as a graph is with
    /// `graph`: no brush is read from a library in which that field is nowhere.
    pub fn read_holding(doc: &Document, field: &str, wanted: impl Fn(&Node) -> bool) -> Self {
        if !doc.unknown.get(DOC_KEY).is_some_and(|stored| writes_field(stored, field)) {
            return Self::default();
        }
        Self::read_where(doc, |root| {
            let mut found = false;
            vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| found |= wanted(n));
            found
        })
    }

    /// The brushes of `doc`'s stored library with a root of art that `wanted` holds for.
    fn read_where(doc: &Document, wanted: impl Fn(&Node) -> bool) -> Self {
        let Some(stored) = doc.unknown.get(DOC_KEY) else { return Self::default() };
        let Some(list) = stored.as_array() else { return Self::default() };
        let (mut parsed, slots): (Vec<Brush>, Vec<usize>) = crate::parse_library_entries(stored).unzip();
        let own_names: Vec<String> = parsed.iter().map(|b| b.name.clone()).collect();
        crate::number_repeated_names(&mut parsed);
        let mut entries = vec![];
        for (index, ((mut brush, own_name), slot)) in parsed.into_iter().zip(own_names).zip(slots).enumerate() {
            let Some(raw) = list.get(slot) else { continue };
            if !brush.art().into_iter().any(&wanted) {
                continue;
            }
            // The entry keeps the name it was read with; the owner has the one the library lists.
            let name = std::mem::replace(&mut brush.name, own_name);
            let art: Vec<(Arc<Node>, Value)> = brush
                .art()
                .into_iter()
                .zip(tiles(&brush))
                .map(|(n, tile)| {
                    let mut owner = json!({ "kind": "brush", "name": name, "index": index });
                    if let Some(tile) = tile {
                        owner["tile"] = json!(tile);
                    }
                    (Arc::new(n.clone()), owner)
                })
                .collect();
            if !art.is_empty() {
                entries.push(Entry { slot, raw: raw.clone(), brush, art, numbered: None });
            }
        }
        Self { entries, read_entries: list.len() }
    }

    /// Gives the objects of the stored brushes' art that holds images or placed documents ids of
    /// their own in `doc`'s library, as [`Self::mount`] gives them, and writes the brushes whose
    /// ids changed back. Does nothing while art is set on `doc` ([`Document::mounted_art`]).
    pub fn persist_ids(doc: &mut Document) {
        if !doc.mounted_art.is_empty() {
            return;
        }
        let mut art = Self::read(doc);
        if !art.is_empty() {
            art.mount(doc);
            art.write_entries(doc);
        }
    }

    /// The selected projection contains no stored brush art.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Each root of the art, with the name that the Brushes panel lists its brush under and the number of
    /// the tile it is ([`Brush::numbered_art`]).
    pub fn roots(&self) -> impl Iterator<Item = (&str, usize, &Arc<Node>)> {
        self.entries.iter().flat_map(|e| {
            e.brush.numbered_art().into_iter().zip(&e.art).map(|((tile, _), (art, owner))| {
                let name = owner.get("name").and_then(Value::as_str).unwrap_or_default();
                (name, tile, art)
            })
        })
    }

    /// Calls `f` with each of the [`Self::roots`] to change, and writes the brushes whose art it changed into
    /// the library of `doc`, the document the art was read from: each into its entry, found as
    /// [`Self::write_back`] finds it. The fields of that entry that the brush doesn't have stay, and so do the
    /// other entries, those that don't read as a brush included. An error of `f` leaves the library as it is.
    pub fn edit<E>(self, doc: &mut Document, mut f: impl FnMut(&str, usize, &mut Arc<Node>) -> Result<(), E>) -> Result<(), E> {
        let mut edited = vec![];
        for (name, tile, art) in self.roots() {
            let mut art = Arc::clone(art);
            f(name, tile, &mut art)?;
            edited.push(art);
        }
        self.write(doc, edited);
        Ok(())
    }

    /// Sets the art on `doc` as [`Document::mounted_art`], each object with an id of its own
    /// ([`Document::number_mounted_art`]: an id another stored object has, or none, is replaced, and
    /// the id counter stands above them all).
    pub fn mount(&mut self, doc: &mut Document) {
        self.mount_as_stored(doc);
        doc.number_mounted_art();
        let mut numbered = doc.mounted_art.iter().map(|(n, _)| Arc::clone(n));
        for e in &mut self.entries {
            e.numbered = Some(numbered.by_ref().take(e.art.len()).collect());
        }
    }

    /// Sets the art on `doc` as [`Document::mounted_art`] with the ids it is stored with, the id
    /// counter left as it is: what a save looks through, writing back only the brushes whose art it
    /// changed ([`Self::write_back`]).
    pub fn mount_as_stored(&self, doc: &mut Document) {
        doc.mounted_art = self.entries.iter().flat_map(|e| e.art.iter().cloned()).collect();
    }

    /// Takes [`Document::mounted_art`] off `doc` and writes each brush whose art changed (new ids
    /// included) back into its library entry: the entry at its index when that entry is as it was
    /// read or reads as the brush as it was apart from its name, else the first entry that reads as
    /// the brush as it was, else the first that does apart from its name. An entry found apart from
    /// its name keeps that name (the library was written again meanwhile, as placing a document's
    /// brushes into it does, numbering a repeated name). A changed entry keeps the fields that the
    /// brush doesn't have ([`update_entry`]), and the other entries are left as they are. Then the
    /// art of brushes added meanwhile gets ids of its own ([`Self::persist_ids`]).
    pub fn write_back(self, doc: &mut Document) {
        let read_entries = self.read_entries;
        self.write_entries(doc);
        if doc.unknown.get(DOC_KEY).and_then(Value::as_array).map(Vec::len) != Some(read_entries) {
            Self::persist_ids(doc);
        }
    }

    /// [`Self::write_back`] without giving ids to the art of brushes added meanwhile.
    fn write_entries(self, doc: &mut Document) {
        let mounted = std::mem::take(&mut doc.mounted_art).into_iter().map(|(n, _)| n).collect();
        self.write(doc, mounted);
    }

    /// Writes `art`, the [`Self::roots`] in their order as they are now, into the library of `doc`, as
    /// [`Self::write_back`] says. The clipping path of each clip in a changed brush is stored first, as
    /// [`crate::store`] stores it. A brush that is stored the same as before keeps its entry: the measured
    /// bounds of type are not stored.
    fn write(self, doc: &mut Document, art: Vec<Arc<Node>>) {
        let mut art = art.into_iter();
        let mut changed = vec![];
        for mut e in self.entries {
            let now: Vec<Arc<Node>> = art.by_ref().take(e.art.len()).collect();
            if now.len() != e.art.len() || now.iter().zip(&e.art).all(|(a, (b, _))| Arc::ptr_eq(a, b)) {
                continue;
            }
            let numbered = e.numbered.take().map_or_else(|| e.brush.clone(), |art| e.with_art(art));
            let brush = e.with_art(now);
            changed.push((e, numbered, brush));
        }
        if changed.is_empty() {
            return;
        }
        let Some(list) = doc.unknown.get_mut(DOC_KEY).and_then(Value::as_array_mut) else { return };
        for (Entry { slot, raw, brush: was, .. }, numbered, brush) in changed {
            // The entry's name when it reads as `was` apart from its name.
            let name_of = |entry: &Value| {
                Brush::from_json(entry.clone()).ok().and_then(|mut b| {
                    let name = std::mem::replace(&mut b.name, was.name.clone());
                    (b == was).then_some(name)
                })
            };
            let at = match list.get(slot) {
                Some(entry) if *entry == raw || name_of(entry).is_some() => Some(slot),
                _ => list.iter().position(|e| name_of(e).as_ref() == Some(&was.name)).or_else(|| list.iter().position(|e| name_of(e).is_some())),
            };
            let Some(entry) = at.and_then(|i| list.get_mut(i)) else { continue };
            // First the new ids alone, by which the objects in the entry are found again.
            update_entry_with_copy(entry, &was, &numbered);
            update_entry(entry, &numbered, &brush);
        }
    }
}
