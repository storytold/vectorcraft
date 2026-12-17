//! The Asset Export collection: each object an asset holds gets an id in its dictionary (`artId`,
//! a whole `/Real`), and the `/Document` dictionary gets `DocumentDict/ExportableAssetsKey`, one
//! dictionary per asset keyed by its place in the panel (from 1): its name
//! (`AssetDict/AssetNameKey`) and the ids of its objects (`AssetDict/ArtsKey`, `/Bool` entries
//! keyed by the ids), as [`crate::import`] reads them back. 3D assets, objects not written as
//! themselves and the assets left with none are left out, with a warning. So is what the reader
//! wouldn't keep ([`crate::import::MAX_ASSETS`] and the limits beside it).

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use vectorcraft_doc::{Document, NodeId};

use super::Writer;
use crate::import::{MAX_ASSET_ARTS, MAX_ASSET_MEMBERS, MAX_ASSET_TAGGED, MAX_ASSETS};
use crate::ps;

pub(in crate::ai_editing) const ASSETS: &str = "3D assets, and the objects of assets that aren't written as themselves, are left out of the Asset Export collection in the editing data for other apps";
pub(in crate::ai_editing) const ASSET_LIMITS: &str = "assets past 10,000, objects of an asset past 10,000, and objects of assets past 1,000,000 in all are left out of the Asset Export collection in the editing data for other apps";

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
        if self.asset_order.len() >= MAX_ASSET_TAGGED {
            self.asset_refused.insert(n);
            return None;
        }
        self.asset_written.insert(n);
        self.asset_order.push(n);
        Some(id)
    }

    /// Takes back the ids of the objects written since `mark` (`asset_order`'s length then), when
    /// their lines are taken back out: the art written in their place doesn't carry them.
    pub(super) fn assets_back(&mut self, mark: usize) {
        for n in self.asset_order.drain(mark.min(self.asset_order.len())..) {
            self.asset_written.remove(&n);
        }
    }

    /// The `/Document` dictionary's entry for the collection, once the art is written (empty
    /// without assets).
    pub(in crate::ai_editing) fn asset_collection(&mut self) -> String {
        let doc = self.doc;
        let mut s = String::new();
        let mut key = 0;
        let mut left_out = false;
        // The reader keeps as many assets, ids of an asset and object ids in all as these.
        let (mut members, mut cut) = (MAX_ASSET_MEMBERS, !self.asset_refused.is_empty());
        for a in &doc.assets {
            let mut seen = HashSet::new();
            let written: Vec<u64> = a
                .nodes
                .iter()
                .filter(|id| self.asset_written.contains(id))
                .filter_map(|id| self.asset_ids.get(id).copied())
                .filter(|id| seen.insert(*id))
                .collect();
            let refused = a.nodes.iter().filter(|id| self.asset_refused.contains(id)).count();
            let live = a.nodes.iter().filter(|id| doc.node(**id).is_some()).count();
            left_out |= a.format_3d.is_some() || written.len() + refused < live;
            if a.format_3d.is_some() || written.is_empty() {
                continue;
            }
            let kept = written.len().min(MAX_ASSET_ARTS).min(members);
            cut |= kept < written.len() || key == MAX_ASSETS;
            if kept == 0 || key == MAX_ASSETS {
                continue;
            }
            members -= kept;
            key += 1;
            let _ = writeln!(s, "%_/Dictionary :\n%_{} /UnicodeString (AssetDict/AssetNameKey) ,\n%_/Dictionary :", ps::bytes(a.name.as_bytes()));
            for id in &written[..kept] {
                let _ = writeln!(s, "%_1 /Bool ({id}) ,");
            }
            let _ = writeln!(s, "%_; (AssetDict/ArtsKey) ,\n%_; ({key}) ,");
        }
        if cut {
            self.warn(ASSET_LIMITS);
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
