//! The Asset Export collection: each object's dictionary gives it an id (`artId`, a whole
//! `/Real`), and the `/Document` dictionary's `DocumentDict/ExportableAssetsKey` dictionary holds
//! one dictionary per asset, under a key that orders them: its name
//! (`AssetDict/AssetNameKey`) and the ids of its art (`AssetDict/ArtsKey`, a dictionary of `/Bool`
//! entries keyed by the ids). Each asset opens holding the objects with those ids; an id that
//! names a layer (Illustrator lists the art's layer too) or no object is left out, and an asset
//! left with no objects doesn't open.

use std::collections::{HashMap, HashSet};

use vectorcraft_doc::ExportAsset;

use super::{Document, NodeId, NodeKind, Obj, Reader};

/// The `/Document` dictionary's entry with the assets.
const ASSETS_KEY: &str = "DocumentDict/ExportableAssetsKey";
/// Most assets read from one file.
pub const MAX_ASSETS: usize = 10_000;
/// Most ids one asset lists.
pub const MAX_ARTS: usize = 10_000;
/// Most objects whose ids are kept.
pub const MAX_TAGGED: usize = 1_000_000;
/// Most object ids the assets resolve to, all together: an id can name many objects, and many
/// assets can list it.
pub const MAX_MEMBERS: usize = 1_000_000;
/// The note when a limit above cuts the collection short.
pub(super) const CUT: &str = "the Asset Export collection has more assets, art or ids than VectorCraft reads: the assets past its limits are left out or hold less of their art";

/// An asset of the collection.
#[derive(Debug)]
struct Record {
    /// Its key in the collection, which orders the assets (a number in the files).
    key: String,
    /// Its name; empty: named as a new asset is.
    name: String,
    /// The ids of its art, in the file's order.
    arts: Vec<u64>,
}

/// The assets and object ids read, for [`apply`].
#[derive(Debug, Default)]
pub(super) struct Assets {
    records: Vec<Record>,
    /// The ids that the records list, all together.
    listed: HashSet<u64>,
    /// The objects with each `artId`.
    ids: HashMap<u64, Vec<NodeId>>,
    tagged: usize,
    /// Whether a collection was found: only the first `/Document` dictionary's is read, empty or not.
    present: bool,
}

impl Assets {
    /// The objects that the recorded assets list.
    pub(super) fn listed_members(&self) -> impl Iterator<Item = &NodeId> {
        self.listed.iter().filter_map(|id| self.ids.get(id)).flatten()
    }

    /// The objects that the ids name.
    pub(super) fn members_mut(&mut self) -> impl Iterator<Item = &mut NodeId> {
        self.ids.values_mut().flatten()
    }
}

/// A whole, non-negative id.
fn id_of(v: f64) -> Option<u64> {
    (v.is_finite() && v >= 0.0 && v.fract() == 0.0 && v < 9.0e15).then_some(v as u64)
}

impl Reader<'_> {
    /// The Asset Export collection of the `/Document` dictionary `o` (the first one read).
    pub(super) fn asset_data(&mut self, o: &Obj) {
        if self.assets.present {
            return;
        }
        let Some(list) = super::document::find_entry(o, ASSETS_KEY, 0) else { return };
        self.assets.present = true;
        let mut cut = list.entries.len() > MAX_ASSETS;
        for (key, vals) in list.entries.iter().take(MAX_ASSETS) {
            let Some(asset) = vals.iter().find_map(super::V::obj) else { continue };
            let name = self.names.entry(asset, "AssetDict/AssetNameKey").unwrap_or_default();
            let Some(arts) = asset.obj("AssetDict/ArtsKey") else { continue };
            cut |= arts.entries.len() > MAX_ARTS;
            // An id listed twice is the same art: it is looked up once.
            let mut seen = HashSet::new();
            let arts: Vec<u64> = arts
                .entries
                .iter()
                .take(MAX_ARTS)
                .filter(|(_, v)| matches!(v.as_slice(), [super::V::Num(on), super::V::Name(t)] if *on == 1.0 && t == "Bool"))
                .filter_map(|(k, _)| k.as_deref()?.trim().parse::<f64>().ok().and_then(id_of))
                .filter(|id| seen.insert(*id))
                .collect();
            self.assets.listed.extend(&arts);
            self.assets.records.push(Record { key: key.clone().unwrap_or_default(), name, arts });
        }
        if cut {
            self.warn(CUT);
        }
    }

    /// Whether an asset lists the `artId` that an object's dictionary `o` has, or may: no collection
    /// has been read yet, and one can follow the art.
    pub(super) fn asset_may_list(&self, o: &Obj) -> bool {
        o.nums("artId").first().copied().and_then(id_of).is_some_and(|id| !self.assets.present || self.assets.listed.contains(&id))
    }

    /// The `artId` an object's dictionary `o` gives the last object (not a layer).
    pub(super) fn asset_art(&mut self, o: &Obj) {
        let Some(id) = o.nums("artId").first().copied().and_then(id_of) else { return };
        let Some(node) = self.last_object().filter(|n| !matches!(n.kind, NodeKind::Layer { .. })).map(|n| n.id) else { return };
        if self.assets.tagged >= MAX_TAGGED {
            self.warn(CUT);
            return;
        }
        self.assets.tagged += 1;
        if self.assets.listed.contains(&id) {
            self.referenced.insert(node);
        }
        self.assets.ids.entry(id).or_default().push(node);
    }
}

/// Give `doc` the assets of `found`, in the order of their keys (numbers first, smallest first),
/// each holding the objects still in the document that its ids name, or in `held`: the contents
/// of envelopes of type that wait for their type, which go back into the document when the
/// envelope opens live, and the drawn steps a live blend may be again (objects that don't go back
/// are taken out of the assets once the document is built, [`Document::prune_assets`]).
pub(super) fn apply(doc: &mut Document, found: &Assets, held: &HashSet<NodeId>) -> bool {
    apply_within(doc, found, held, MAX_MEMBERS)
}

/// [`apply`], resolving at most `limit` object ids in all. → whether that cut the assets short.
fn apply_within(doc: &mut Document, found: &Assets, held: &HashSet<NodeId>, limit: usize) -> bool {
    let mut records: Vec<&Record> = found.records.iter().collect();
    records.sort_by_key(|r| r.key.trim().parse::<u64>().map_or((1, 0), |n| (0, n)));
    // Looked up together, in one walk of the document: the ids of objects that aren't on its layers (in an
    // opacity mask, say) would take a walk each.
    let listed = records.iter().flat_map(|r| &r.arts).filter_map(|a| found.ids.get(a)).flatten().copied();
    let there = doc.index_paths(listed.take(limit));
    let (mut left, mut cut) = (limit, false);
    let mut unnamed = vec![];
    for r in records {
        let mut seen = HashSet::new();
        let mut nodes = vec![];
        for id in r.arts.iter().filter_map(|a| found.ids.get(a)).flatten() {
            if left == 0 {
                cut = true;
                break;
            }
            left -= 1;
            if (there.contains_key(id) || held.contains(id)) && seen.insert(*id) {
                nodes.push(*id);
            }
        }
        if nodes.is_empty() {
            continue;
        }
        // An unnamed asset that may go again, none of its objects being in the document, is named
        // last, so the others are numbered as if it weren't there.
        let named = !r.name.trim().is_empty();
        let name = match named {
            true => r.name.clone(),
            false if nodes.iter().any(|id| there.contains_key(id)) => doc.next_asset_name(),
            false => {
                unnamed.push(doc.assets.len());
                String::new()
            }
        };
        let id = doc.alloc_id().0;
        doc.assets.push(ExportAsset { id, name, nodes, format_3d: None });
    }
    for i in unnamed {
        let name = doc.next_asset_name();
        if let Some(a) = doc.assets.get_mut(i) {
            a.name = name;
        }
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::{Appearance, Node};

    /// The assets resolve no more object ids than the limit, all together: those past it are left
    /// out, and that is reported.
    #[test]
    fn the_assets_resolve_no_more_ids_than_the_limit() {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let square = || {
            kurbo::BezPath::from_vec(vec![
                kurbo::PathEl::MoveTo((0.0, 0.0).into()),
                kurbo::PathEl::LineTo((1.0, 0.0).into()),
                kurbo::PathEl::LineTo((1.0, 1.0).into()),
                kurbo::PathEl::ClosePath,
            ])
        };
        let objects: Vec<NodeId> = (0..3)
            .map(|i| {
                let id = doc.alloc_id();
                doc.insert(Some(layer), i, Node::path(id, craft_geom::PathData::from_bezpath(&square()), Appearance::default())).unwrap()
            })
            .collect();
        let record = |key: &str, name: &str| Record { key: key.into(), name: name.into(), arts: vec![7] };
        let found = Assets {
            records: vec![record("1", "A"), record("2", "B")],
            listed: HashSet::from([7]),
            ids: HashMap::from([(7, objects.clone())]),
            tagged: 3,
            present: true,
        };
        let members = |doc: &Document| doc.assets.iter().map(|a| (a.name.clone(), a.nodes.clone())).collect::<Vec<_>>();
        let mut whole = doc.clone();
        assert!(!apply_within(&mut whole, &found, &HashSet::new(), 6));
        assert_eq!(members(&whole), [("A".to_string(), objects.clone()), ("B".to_string(), objects.clone())]);
        let mut cut = doc.clone();
        assert!(apply_within(&mut cut, &found, &HashSet::new(), 4));
        assert_eq!(members(&cut), [("A".to_string(), objects.clone()), ("B".to_string(), vec![objects[0]])]);
        // An unnamed asset of held objects alone is numbered after the unnamed ones of the document's
        // objects, in its place among them.
        let held = NodeId(9_000);
        let mut found = found;
        found.records = vec![Record { arts: vec![8], ..record("1", "") }, record("2", "")];
        found.ids.insert(8, vec![held]);
        assert!(!apply_within(&mut doc, &found, &HashSet::from([held]), 6));
        assert_eq!(members(&doc), [("Asset 2".to_string(), vec![held]), ("Asset 1".to_string(), objects)]);
    }

    /// The assets' objects are looked up in one walk of the document, however many of their ids name
    /// objects that aren't on its layers. An object that waits for its envelope is still held, in an
    /// unnamed asset too.
    #[test]
    fn asset_ids_that_are_not_on_the_layers_take_one_walk() {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let there: Vec<NodeId> = (0..3)
            .map(|i| {
                let id = doc.alloc_id();
                doc.insert(Some(layer), i, Node::group(id, vec![])).unwrap()
            })
            .collect();
        let gone: Vec<NodeId> = (0..20).map(|_| doc.alloc_id()).collect();
        let waiting = doc.alloc_id();
        let record = |key: &str, arts: &[u64]| Record { key: key.into(), name: key.into(), arts: arts.to_vec() };
        let unnamed = Record { name: String::new(), ..record("4", &[2, 3]) };
        let found = Assets {
            records: vec![record("1", &[1, 2, 3]), record("2", &[2]), record("3", &[3, 1]), unnamed],
            listed: HashSet::from([1, 2, 3]),
            ids: HashMap::from([(1, there.clone()), (2, gone), (3, vec![waiting])]),
            tagged: 24,
            present: true,
        };
        let walks = vectorcraft_doc::tree_walks();
        assert!(!apply(&mut doc, &found, &HashSet::from([waiting])));
        assert_eq!(vectorcraft_doc::tree_walks() - walks, 1, "walks of the document");
        let members: Vec<(&str, &[NodeId])> = doc.assets.iter().map(|a| (a.name.as_str(), a.nodes.as_slice())).collect();
        let (all, turned) = ([&there[..], &[waiting][..]].concat(), [&[waiting][..], &there[..]].concat());
        assert_eq!(members, [("1", &all[..]), ("3", &turned[..]), ("Asset 1", &[waiting][..])]);
    }
}
