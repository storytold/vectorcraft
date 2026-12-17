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
const MAX_ASSETS: usize = 10_000;
/// Most ids one asset lists.
const MAX_ARTS: usize = 10_000;
/// Most objects whose ids are kept.
const MAX_TAGGED: usize = 1_000_000;
/// The note when a limit above cuts the collection short.
const CUT: &str = "the Asset Export collection has more assets, art or ids than VectorCraft reads: the assets past its limits are left out or hold less of their art";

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
    /// The objects with each `artId`.
    ids: HashMap<u64, Vec<NodeId>>,
    tagged: usize,
    /// Whether a collection was found: only the first `/Document` dictionary's is read, empty or not.
    present: bool,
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
            let arts = arts
                .entries
                .iter()
                .take(MAX_ARTS)
                .filter(|(_, v)| matches!(v.as_slice(), [super::V::Num(on), super::V::Name(t)] if *on == 1.0 && t == "Bool"))
                .filter_map(|(k, _)| k.as_deref()?.trim().parse::<f64>().ok().and_then(id_of))
                .filter(|id| seen.insert(*id))
                .collect();
            self.assets.records.push(Record { key: key.clone().unwrap_or_default(), name, arts });
        }
        if cut {
            self.warn(CUT);
        }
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
        self.assets.ids.entry(id).or_default().push(node);
    }
}

/// Give `doc` the assets of `found`, in the order of their keys (numbers first, smallest first),
/// each holding the objects still in the document that its ids name.
pub(super) fn apply(doc: &mut Document, found: &Assets) {
    let mut records: Vec<&Record> = found.records.iter().collect();
    records.sort_by_key(|r| r.key.trim().parse::<u64>().map_or((1, 0), |n| (0, n)));
    for r in records {
        let mut seen = HashSet::new();
        let nodes: Vec<NodeId> =
            r.arts.iter().filter_map(|a| found.ids.get(a)).flatten().copied().filter(|id| doc.node(*id).is_some() && seen.insert(*id)).collect();
        if nodes.is_empty() {
            continue;
        }
        let name = if r.name.trim().is_empty() { doc.next_asset_name() } else { r.name.clone() };
        let id = doc.alloc_id().0;
        doc.assets.push(ExportAsset { id, name, nodes, format_3d: None });
    }
}
