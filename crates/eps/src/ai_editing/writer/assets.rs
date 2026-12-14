//! The Asset Export collection: each object an asset holds gets an id in its dictionary (`artId`,
//! a whole `/Real`), and the `/Document` dictionary gets `DocumentDict/ExportableAssetsKey`, one
//! dictionary per asset keyed by its place in the panel (from 1): its name
//! (`AssetDict/AssetNameKey`) and the ids of its objects (`AssetDict/ArtsKey`, `/Bool` entries
//! keyed by the ids), as [`crate::import`] reads them back. 3D assets, objects not written as
//! themselves and the assets left with none are left out, with a warning.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use vectorcraft_doc::{Document, NodeId};

use super::Writer;
use crate::ps;

pub(in crate::ai_editing) const ASSETS: &str = "3D assets, and the objects of assets that aren't written as themselves, are left out of the Asset Export collection in the editing data for other apps";

/// The id each object of the document's picture assets is written with, from 2 (Illustrator
/// gives its layer 1), in the order the assets name them.
pub(super) fn art_ids(doc: &Document) -> HashMap<NodeId, u64> {
    let mut ids = HashMap::new();
    for id in doc.assets.iter().filter(|a| a.format_3d.is_none()).flat_map(|a| &a.nodes) {
        let next = ids.len() as u64 + 2;
        ids.entry(*id).or_insert(next);
    }
    ids
}

impl Writer<'_> {
    /// The id `n`'s dictionary gives it, when an asset holds it and it is written as itself.
    pub(super) fn asset_id(&mut self, n: NodeId) -> Option<u64> {
        if self.drawn > 0 || self.in_look || self.asset_written.contains(&n) {
            return None;
        }
        let id = *self.asset_ids.get(&n)?;
        self.asset_written.insert(n);
        Some(id)
    }

    /// The `/Document` dictionary's entry for the collection, once the art is written (empty
    /// without assets).
    pub(in crate::ai_editing) fn asset_collection(&mut self) -> String {
        let doc = self.doc;
        let mut s = String::new();
        let mut key = 0;
        let mut left_out = false;
        for a in &doc.assets {
            let written: HashSet<u64> =
                a.nodes.iter().filter(|id| self.asset_written.contains(id)).filter_map(|id| self.asset_ids.get(id).copied()).collect();
            let live = a.nodes.iter().filter(|id| doc.node(**id).is_some()).count();
            left_out |= a.format_3d.is_some() || written.len() < live;
            if a.format_3d.is_some() || written.is_empty() {
                continue;
            }
            key += 1;
            let _ = writeln!(s, "%_/Dictionary :\n%_{} /UnicodeString (AssetDict/AssetNameKey) ,\n%_/Dictionary :", ps::bytes(a.name.as_bytes()));
            for id in a.nodes.iter().filter_map(|id| self.asset_ids.get(id)).filter(|id| written.contains(id)) {
                let _ = writeln!(s, "%_1 /Bool ({id}) ,");
            }
            let _ = writeln!(s, "%_; (AssetDict/ArtsKey) ,\n%_; ({key}) ,");
        }
        if left_out {
            self.warn(ASSETS);
        }
        if s.is_empty() {
            return s;
        }
        format!("%_/Dictionary :\n{s}%_; (DocumentDict/ExportableAssetsKey) ,\n")
    }
}
