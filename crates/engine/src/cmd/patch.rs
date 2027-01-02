//! `document.patch`: many node-level changes as one undo step, in the document's own JSON (the
//! form `document.node` returns). For callers that keep their own copy of the art and write back
//! what changed, such as scripts, where one command per change would not scale.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageBlob, Node, NodeId, NodeKind, Selection};

use super::globaledit::MeshEffect;
use super::patterncmds::PatternOptions;
use super::{CommandSpec, bad, cmd, has_doc};
use crate::session::{DragNumbers, Edit, drag_numbers, drag_selection, drop_lost_targets, moved_whole};
use crate::{Result, Session};

pub(crate) const CMD: &str = "document.patch";

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "document.patch",
        "Patch Document",
        [],
        None,
        "{uid, revision, identity (the document the caller's copy came from, as document.inspect or the last patch returned them: another document, or the same one after a revert, is an error, and a later revision too unless the patch carries keep), label?: undo step name (default \"Edit\"), extend?: step (the `step` an earlier patch reported: the patch adds to that undo step while it is the newest one, also once the edits after it are undone; otherwise it records its own), editLocked?: true lets the patch change locked art (for a client acting for the user, as a script does), remove?: [ids] (the last layer stays, unless the patch inserts another), replace?: [object JSON with its id (a container sent without its children keeps them; one sent with them holds only objects it held, in any order)], insert?: [{parent: id|null|{new: k} (null: the layer list; {new: k}: the k-th insert, an earlier one), index?: position among the parent's children (bottom first; default: on top), node: object JSON as document.node returns it (its ids are replaced with new ones)}], order?: [{parent: id|null|{new: k}, children: [id|{new: k}]}] (the parent's children become exactly these, bottom first; listed objects from elsewhere move here as they are. A compound path draws its paths with its own appearance. A path moved out keeps its own stored appearance, which Make Compound Path clears. To give it the compound path's fill and stroke, use replace with the compound path's appearance; {new: k} places the k-th insert), threads?: [[id|{new: k}]] (each list of frames, area type or type on a path, becomes one thread, in that order, which the threads they were in lose; a list of one frame takes it out of its thread; the stories flow again), keep?: {objects: [ids], lists: [parent id|null], patterns?: [names], symbols?: [names]} (what changed since the caller's copy of the document, which the patch leaves out, with the removes and the containers sent with their children that hold any of it), patterns?: [{name, tile?: [x, y, width, height], art?: [object JSON], tileType?: {type: grid|brickByRow|brickByColumn|hexByColumn|hexByRow, offset?: brick offset}, overlap?: {rightInFront?: bool, bottomInFront?: bool}, hSpacing?, vSpacing?, sizeTileToArt?: bool}] (a new pattern swatch, or an existing one's with what's given replaced and its other options kept; a tile given turns Size Tile to Art off), symbols?: [{name, art: object JSON}] (a new symbol, or an existing one's art, in the symbol's space, replaced: its instances keep their transforms; ruler guides in the art of a symbol or pattern are left out), images?: [{mime: image/…, dataBase64}] (encoded images the objects show, each kept under its content key, img and the 64-bit FNV-1a hash of its bytes in 16 hex digits, which an image object's key names)} applied in that order, the images, patterns and symbols first, as one undo step; art locked when the patch starts (a locked layer, group or object with all it holds) stays as it was but for its Lock and Show flags: a patch that changes it, moves it out of its layer or group, removes it, puts anything in it or changes a thread through it is an error and changes nothing (but with editLocked); what follows other art or a definition still does: an instance shows its symbol's new art, and a dimension of removed art loses its link; during an interaction (a drag) it applies beneath it, with no undo step of its own (label and extend don't apply), leaving out the objects, patterns and symbols the interaction changed too, and a patch that reshapes a path or a mesh, or gives the points of a blend's spine other numbers, ends a tool's drag of those points without keeping the drag (one that only moves the path, mesh or blend as a whole does not end it) → {uid, revision, identity (the base of the next patch; the revision can be older than the document's when the patch changed how a blend places or turns what a tool is dragging or drawing, hid or locked a drag target, or changed the bounds a resize measures, and the shown preview was applied again or cleared: read the document again, or send keep), ids: [the new id of each insert, null for one left out], step?: the undo step the patch recorded or added to (left out when it changed nothing, and during an interaction), skipped?: [the objects left out, and the parents whose order it left out], skippedLayers?: true (it left out the layer list's order), skippedInserts?: [the inserts left out, by index: those into a container only the interaction's preview has, and in it], skippedPatterns?: [names], skippedSymbols?: [names]}",
        has_doc,
        patch
    )]
}

/// One place an object ends up in an `order` list: an existing object, or the k-th insert.
enum Slot {
    Old(NodeId),
    New(usize),
}

/// Where an insert or an order list goes: the layer list, an existing object, or the k-th insert.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Parent {
    Layers,
    Old(NodeId),
    New(usize),
}

/// A parsed patch.
struct Ops {
    remove: Vec<NodeId>,
    inserts: Vec<(Parent, Option<usize>, Node)>,
    /// Each object, and whether it keeps its children.
    replaces: Vec<(Node, bool)>,
    orders: Vec<(Parent, Vec<Slot>)>,
    threads: Vec<Vec<Slot>>,
    patterns: Vec<PatternEntry>,
    symbols: Vec<(String, Node)>,
    images: Vec<ImageBlob>,
    /// The inserts left out ([`leave_out`]): the others keep their `{new: k}`.
    dropped: HashSet<usize>,
    /// Whether locked art may change: for a client acting for the user, as a script does.
    edit_locked: bool,
}

impl Ops {
    /// Whether the patch needs IDs for new art.
    fn allocates_art_ids(&self) -> bool {
        !self.inserts.is_empty()
            || !self.symbols.is_empty()
            || self.patterns.iter().flat_map(|p| p.art.iter().flatten()).any(|node| !node.is_ruler_guide())
            || self.replaces.iter().any(|(node, _)| holds_mask_art(node))
    }

    /// Whether `doc` has all of it already: it would change nothing.
    fn changes_nothing(&self, doc: &Document) -> bool {
        let is_same = |(node, keep): &(Node, bool)| {
            doc.node(node.id).is_some_and(|old| {
                // JSON leaves out the mark of a clipping path that is not a plain path, and where a
                // clipping path lies among the members of its clip.
                let mut node = node.clone();
                node.set_clipping_path(old.is_clipping_path());
                let mut old = if *keep { without_children(old) } else { old.clone() };
                doc.overrides_to_file_order(&mut old);
                old.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
                // Nor does it have the layout that type keeps between edits.
                without_layout(&old) == without_layout(&node)
            })
        };
        let is_in_order = |(parent, slots): &(Parent, Vec<Slot>)| {
            let parent = match parent {
                Parent::Layers => None,
                Parent::Old(id) => Some(*id),
                Parent::New(_) => return false,
            };
            let is_at = |(child, slot): (&Arc<Node>, &Slot)| matches!(slot, Slot::Old(id) if *id == child.id);
            doc.children(parent).is_some_and(|children| children.len() == slots.len() && children.iter().zip(slots).all(is_at))
        };
        self.remove.is_empty()
            && self.inserts.len() == self.dropped.len()
            && self.threads.is_empty()
            && self.patterns.is_empty()
            && self.symbols.is_empty()
            && self.images.iter().all(|image| doc.images.contains_key(&image.content_key()))
            && self.orders.iter().all(is_in_order)
            && self.replaces.iter().all(is_same)
    }
}

/// A pattern a patch sets: its name, its tile and art when given, and its options.
struct PatternEntry {
    name: String,
    tile: Option<Rect>,
    art: Option<Vec<Node>>,
    options: PatternOptions,
}

/// What a patch left out: objects, the layer list's order, and patterns and symbols by name.
#[derive(Default)]
struct Skipped {
    objects: Vec<u64>,
    layers: bool,
    /// The inserts left out, by their index.
    inserts: Vec<usize>,
    patterns: Vec<String>,
    symbols: Vec<String>,
}

fn patch(s: &mut Session, p: &Value) -> Result<Value> {
    let label = super::recorded_text(p, "label", CMD)?.unwrap_or("Edit").to_owned();
    let mut ops = parse(p)?;
    let keep = p.get("keep").filter(|keep| !keep.is_null()).map(Touched::parse).transpose()?;
    // The document the client's copy came from, as `document.inspect` or its last patch gave
    // it: another document, or the same one after a revert, refuses the patch; a later revision
    // only with `keep`, which names what changed since. A replay runs on the document it was
    // recorded on, in a session of its own.
    if !s.replaying() {
        let st = s.doc()?;
        let stale = || bad(CMD, "The document changed. Read it again before patching.");
        if p.get("uid").and_then(Value::as_u64) != Some(st.uid) || !st.has_draft_identity(CMD, p.get("identity").and_then(Value::as_str))? {
            return Err(stale());
        }
        let revision = p.get("revision").and_then(Value::as_u64).ok_or_else(|| bad(CMD, "revision must be the document's revision"))?;
        if revision != st.revision && keep.is_none() {
            return Err(stale());
        }
    }
    if s.in_interaction() {
        let (ids, skipped) = beneath_interaction(s, &mut ops, keep.unwrap_or_default())?;
        return based(s, result(&ids, Some(skipped)));
    }
    let skipped = match keep {
        Some(keep) => {
            let doc = &s.doc()?.doc;
            Some(leave_out(&mut ops, &keep, doc, doc))
        }
        None => None,
    };
    // All of it left out, or there already: nothing to record.
    if ops.changes_nothing(&s.doc()?.doc) {
        return based(s, result(&[], skipped));
    }
    // The step the caller's last patch reported: added to while it is the newest step, so an edit
    // made since keeps its own step, and this patch records one.
    let extend = match p.get("extend") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| bad(CMD, "extend must be the step a patch reported"))?),
    };
    let before = s.doc()?.history.step().0;
    let extending = extend == Some(before) && s.extend_newest_undo_step();
    let ids = s.edit(&label, |doc, _| apply(doc, &mut ops));
    if extending {
        s.end_extended_undo_step();
    }
    let ids = ids?;
    if extending {
        // An edit, though it records no step of its own: what was undone before it is gone.
        s.doc_mut()?.clear_redo();
    }
    // A patch that changed nothing recorded no step: the newest is another edit's.
    let after = s.doc()?.history.step().0;
    let step = (after != before || extending).then_some(after);
    let mut result = result(&ids, skipped);
    if let Some(step) = step {
        result["step"] = json!(step);
    }
    based(s, result)
}

/// Adds the document's `uid`, `revision` and `identity` to the result for the next patch.
/// The identity is null without random numbers.
fn based(s: &Session, mut result: Value) -> Result<Value> {
    let st = s.doc()?;
    result["uid"] = json!(st.uid);
    result["revision"] = json!(st.revision);
    result["identity"] = json!(st.svg_source_draft_identity());
    Ok(result)
}

fn result(ids: &[Option<u64>], skipped: Option<Skipped>) -> Value {
    let mut result = json!({ "ids": ids });
    if let Some(skipped) = skipped {
        result["skipped"] = json!(skipped.objects);
        if skipped.layers {
            result["skippedLayers"] = json!(true);
        }
        if !skipped.inserts.is_empty() {
            result["skippedInserts"] = json!(skipped.inserts);
        }
        if !skipped.patterns.is_empty() {
            result["skippedPatterns"] = json!(skipped.patterns);
        }
        if !skipped.symbols.is_empty() {
            result["skippedSymbols"] = json!(skipped.symbols);
        }
    }
    result
}

fn parse(p: &Value) -> Result<Ops> {
    let remove = list(p, "remove")?.iter().map(|v| node_id(v, "remove")).collect::<Result<Vec<_>>>()?;
    let inserts = list(p, "insert")?
        .iter()
        .enumerate()
        .map(|(k, entry)| {
            // A new parent is an insert before this one.
            let parent = parent(entry, k)?;
            let index = match entry.get("index") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    Some(v.as_u64().and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad(CMD, "insert index must be a non-negative integer"))?)
                }
            };
            let node = entry.get("node").ok_or_else(|| bad(CMD, "each insert needs a node"))?;
            Ok((parent, index, parse_node(node.clone(), "insert")?))
        })
        .collect::<Result<Vec<_>>>()?;
    let replaces = list(p, "replace")?
        .iter()
        .map(|node| {
            let keep = keeps_children(node);
            Ok((parse_node(with_empty_children(node, keep), "replace")?, keep))
        })
        .collect::<Result<Vec<_>>>()?;
    let orders = list(p, "order")?
        .iter()
        .map(|entry| {
            let children = entry.get("children").and_then(Value::as_array).ok_or_else(|| bad(CMD, "each order entry needs a children array"))?;
            let slots = children.iter().map(|c| slot(c, inserts.len(), "order")).collect::<Result<Vec<_>>>()?;
            Ok((parent(entry, inserts.len())?, slots))
        })
        .collect::<Result<Vec<_>>>()?;
    let threads = list(p, "threads")?
        .iter()
        .map(|entry| {
            let frames = entry.as_array().ok_or_else(|| bad(CMD, "each thread must be a list of frames"))?;
            frames.iter().map(|f| slot(f, inserts.len(), "threads")).collect::<Result<Vec<_>>>()
        })
        // An empty list names no frame: it changes nothing.
        .filter(|frames| !matches!(frames, Ok(frames) if frames.is_empty()))
        .collect::<Result<Vec<_>>>()?;
    let patterns = list(p, "patterns")?
        .iter()
        .map(|entry| {
            let tile = match entry.get("tile") {
                None | Some(Value::Null) => None,
                Some(tile) => Some(rect(tile).ok_or_else(|| bad(CMD, "patterns: a tile is [x, y, width, height], its size above 0"))?),
            };
            let art = match entry.get("art") {
                None | Some(Value::Null) => None,
                Some(Value::Array(art)) => Some(art.iter().map(|node| parse_node(node.clone(), "patterns")).collect::<Result<Vec<_>>>()?),
                Some(_) => return Err(bad(CMD, "patterns: art must be an array of objects")),
            };
            let options = serde_json::from_value(entry.clone()).map_err(|e| bad(CMD, format!("patterns: {e}")))?;
            Ok(PatternEntry { name: name(entry, "patterns")?, tile, art, options })
        })
        .collect::<Result<Vec<_>>>()?;
    let symbols = list(p, "symbols")?
        .iter()
        .map(|entry| {
            let art = entry.get("art").ok_or_else(|| bad(CMD, "each symbol needs its art"))?;
            Ok((name(entry, "symbols")?, parse_node(art.clone(), "symbols")?))
        })
        .collect::<Result<Vec<_>>>()?;
    let images = list(p, "images")?
        .iter()
        .map(|entry| {
            let mime = entry.get("mime").and_then(Value::as_str).filter(|mime| mime.starts_with("image/"));
            let mime = mime.ok_or_else(|| bad(CMD, "images: each image needs its mime type, image/…"))?;
            let data = entry.get("dataBase64").and_then(Value::as_str).and_then(vectorcraft_format::base64_decode);
            let data = data.ok_or_else(|| bad(CMD, "images: each image needs its bytes as dataBase64"))?;
            Ok(ImageBlob::new(mime, data))
        })
        .collect::<Result<Vec<_>>>()?;
    let edit_locked = super::recorded_switch_or(p, "editLocked", false, CMD)?;
    Ok(Ops { remove, inserts, replaces, orders, threads, patterns, symbols, images, dropped: HashSet::new(), edit_locked })
}

/// An object of a list: an existing object's id, or `{new: k}`, the k-th of `inserts` inserts.
fn slot(value: &Value, inserts: usize, what: &str) -> Result<Slot> {
    match value.get("new") {
        Some(k) => k
            .as_u64()
            .and_then(|k| usize::try_from(k).ok())
            .filter(|k| *k < inserts)
            .map(Slot::New)
            .ok_or_else(|| bad(CMD, "{new: k} must name an insert by its index")),
        None => node_id(value, what).map(Slot::Old),
    }
}

/// Applies `ops` to `doc`. Returns the new ids of the inserts.
fn apply(doc: &mut Document, ops: &mut Ops) -> Result<Vec<Option<u64>>> {
    let locked = (!ops.edit_locked).then(|| Locked::of(doc, !ops.symbols.is_empty()));
    let before = (!ops.threads.is_empty()).then(|| doc.clone());
    // Tags from the client get ids of their own, as a file's do:
    let sent = ops.inserts.iter_mut().map(|(_, _, node)| node).chain(ops.replaces.iter_mut().map(|(node, _)| node));
    let pattern_art = ops.patterns.iter_mut().flat_map(|p| p.art.iter_mut().flatten()).filter(|node| !node.is_ruler_guide());
    let sent = sent.chain(ops.symbols.iter_mut().map(|(_, art)| art)).chain(pattern_art);
    for node in sent {
        doc.tidy_tags_of(node);
    }
    lay_mask_mockups(doc, ops)?;
    // An override's path in the JSON counts from a symbol's art with each clipping path first. Each
    // object is changed as it goes in, by the symbols as the patch leaves them.
    let placed_in = |doc: &Document, node: &Node| {
        let mut node = node.clone();
        doc.overrides_from_file_order(&mut node, &ops.symbols);
        node
    };
    // Images, symbols and patterns first, so the objects can use the new ones. The symbols come before
    // the patterns: a tile sized to its art measures type that can show a symbol inline.
    for image in &ops.images {
        doc.images.entry(image.content_key()).or_insert_with(|| image.clone());
    }
    // The instances the patch does not send go on naming the places they named in the JSON.
    doc.overrides_follow_new_art(&ops.symbols);
    for (name, art) in &ops.symbols {
        let art = placed_in(doc, art);
        super::brushsym::set_symbol(doc, name, &art).map_err(|e| bad(CMD, format!("symbols: {e}")))?;
    }
    // A symbol sent before one that its type shows inline was laid out without that symbol's size, and
    // so was a symbol of the document that shows a sent one. Art sent and a tile sized to the art need
    // the symbols laid out again.
    let measures = ops.patterns.iter().any(|p| p.art.is_some() || p.tile.is_none());
    let sized = (!ops.symbols.is_empty() && measures).then(|| super::inline::symbols_sized(doc));
    for PatternEntry { name, tile, art, options } in &ops.patterns {
        let art: Option<Vec<Node>> = art.as_ref().map(|art| art.iter().map(|n| placed_in(doc, n)).collect());
        let set = super::patterncmds::set_pattern(doc, name, *tile, art.as_deref(), options, sized.as_ref());
        set.map_err(|e| bad(CMD, format!("patterns: {e}")))?;
    }
    doc.remove_many(&ops.remove).map_err(|e| bad(CMD, format!("remove: {e}")))?;
    // Before the inserts, so a container sent with its children keeps the new ones put in it. An
    // object sent with another file has a new link.
    let files = ops.replaces.iter().any(|(node, _)| super::links::holds_link(node)).then(|| super::links::shown_files(doc));
    // The keys of the blends the patch writes that have explicit starts, as those starts number them:
    // a blend sent without its keys has the ones it had.
    let kept = ops.replaces.iter().filter(|(node, keep)| *keep && has_starts(node));
    let mut numbered: Vec<_> = kept.filter_map(|(node, _)| Some((node.id, doc.children(Some(node.id))?.to_vec()))).collect();
    let mut surfaces = changed_surfaces(doc, &ops.replaces);
    for (node, keep) in &ops.replaces {
        let node = placed_in(doc, node);
        replace(doc, node, *keep)?;
    }
    // A replaced object keeps the ids of its opacity-mask art, which may be taken: those get new
    // ones, as a file's do. Inserts, symbols and patterns get new ids anyway.
    if ops.replaces.iter().any(|(node, _)| holds_mask_art(node)) {
        doc.fix_next_id();
    }
    if let Some(files) = files {
        super::links::note_given(doc, files, |_, _| false);
    }
    // New objects get new ids and go in at once, an order list then puts them in their place.
    let mut fresh = Vec::with_capacity(ops.inserts.len());
    for (k, (parent, index, node)) in ops.inserts.iter().enumerate() {
        if ops.dropped.contains(&k) {
            fresh.push(None);
            continue;
        }
        let parent = resolve(*parent, &fresh)?;
        let node = doc.reid_with_connectors(&placed_in(doc, node));
        fresh.push(Some(node.id));
        doc.insert(parent, index.unwrap_or(usize::MAX), node).map_err(|e| bad(CMD, format!("insert: {e}")))?;
    }
    let inserted: Vec<NodeId> = fresh.iter().flatten().copied().collect();
    for node in inserted.iter().filter_map(|id| doc.node(*id)) {
        node.walk(&mut |n| {
            if n.extras().mockup.is_some() {
                surfaces.push(n.id);
            }
        });
    }
    // Text comes without its layout, which is a cache, so lay out what came:
    let mut written: Vec<NodeId> = ops.replaces.iter().map(|(node, _)| node.id).collect();
    written.extend(&inserted);
    super::typecmd::refresh_bounds_of(doc, &written);
    // What came need not be selected, which is all an edit's own check covers, and a clipping
    // group's bounds are its clip's: what was written is checked with all it holds, but for the
    // children a container sent without them keeps.
    let mut held = Vec::new();
    // The lists the patch wrote: those that what it wrote is in, and those it holds.
    let mut lists: HashSet<Option<NodeId>> = written.iter().map(|id| doc.parent_of(*id)).chain(written.iter().copied().map(Some)).collect();
    let whole = ops.replaces.iter().filter(|(_, keep)| !*keep).map(|(node, _)| node.id).chain(inserted.iter().copied());
    for node in whole.filter_map(|id| doc.node(id)) {
        node.walk(&mut |n| {
            held.push(n.id);
            numbered.extend(n.children().filter(|_| has_starts(n)).map(|keys| (n.id, keys.clone())));
            if n.children().is_some() {
                lists.insert(Some(n.id));
            }
        });
    }
    held.extend(ops.replaces.iter().filter(|(_, keep)| *keep).map(|(node, _)| node.id));
    if !crate::sanity::objects_in_range(doc, &held) {
        return Err(bad(CMD, "result would exceed the canvas (coordinates out of range)"));
    }
    let orders = ops
        .orders
        .iter()
        .map(|(parent, slots)| {
            let slots = slots.iter().map(|slot| resolve(Parent::from(slot), &fresh)?.ok_or_else(|| bad(CMD, "order: no such object")));
            Ok((resolve(*parent, &fresh)?, slots.collect::<Result<Vec<_>>>()?))
        })
        .collect::<Result<Vec<(Option<NodeId>, Vec<NodeId>)>>>()?;
    // Every listed object moves to its parent first, so the lists can come in any order.
    gather(doc, &orders)?;
    for (parent, slots) in &orders {
        order(doc, *parent, slots)?;
    }
    if let Some(locked) = &locked {
        locked.keep_clipping_path_places(doc, &orders)?;
    }
    follow_orders(doc, &numbered);
    lists.extend(orders.iter().map(|(parent, _)| *parent));
    settle_lists(doc, lists)?;
    if let Some(before) = &before {
        let threads = ops
            .threads
            .iter()
            .map(|slots| slots.iter().map(|slot| resolve(Parent::from(slot), &fresh)?.ok_or_else(|| bad(CMD, "threads: no such object"))).collect())
            .collect::<Result<Vec<Vec<NodeId>>>>()?;
        super::threads::set_threads(before, doc, &threads).map_err(|e| bad(CMD, format!("threads: {e}")))?;
    }
    // As with deleting layers, the last one stays, but a patch may replace it with a new one.
    if doc.layers.is_empty() {
        return Err(bad(CMD, "a document keeps at least one layer"));
    }
    // Before the check of the locked art, which a new surface moves too.
    for id in surfaces {
        super::mockup::lay(doc, id, CMD)?;
    }
    if let Some(locked) = locked {
        locked.check(doc, orders.iter().filter_map(|(parent, _)| *parent))?;
    }
    Ok(fresh.iter().map(|id| id.map(|id| id.0)).collect())
}

/// Lays the artwork of the Mockups in the opacity-mask art that `ops` sends. Those in the layer tree are
/// laid once they and what they hold are in it, and those of symbols and patterns as these are set.
fn lay_mask_mockups(doc: &Document, ops: &mut Ops) -> Result<()> {
    // An insert is a new object: its mask is no mask of the document's, whatever ids it has.
    let none = super::mockup::MaskMockups::new();
    let dropped = &ops.dropped;
    for (_, (.., node)) in ops.inserts.iter_mut().enumerate().filter(|(k, _)| !dropped.contains(k)) {
        super::mockup::lay_masks(node, &none, doc.canvas, CMD)?;
    }
    if ops.replaces.iter().any(|(node, _)| holds_mask_art(node)) {
        let known = super::mockup::mask_mockups(doc);
        for (node, _) in &mut ops.replaces {
            super::mockup::lay_masks(node, &known, doc.canvas, CMD)?;
        }
    }
    Ok(())
}

/// The Mockups in `replaces` whose surface is not the one they have in `doc`.
fn changed_surfaces(doc: &Document, replaces: &[(Node, bool)]) -> Vec<NodeId> {
    let mut ids = vec![];
    for (node, _) in replaces {
        node.walk(&mut |n| {
            if n.extras().mockup.is_some() && doc.node(n.id).is_some_and(|old| old.extras().mockup != n.extras().mockup) {
                ids.push(n.id);
            }
        });
    }
    ids
}

/// The art locked before a patch: each locked layer, group or object, with what it holds,
/// and the threads that run through any of it. A patch leaves it as it was, but for the objects'
/// own Lock and Show flags, so a client can unlock art and change it in a later patch.
struct Locked {
    /// The outermost locked objects, under their parents (`None`: the layer list).
    roots: Vec<(Option<NodeId>, Arc<Node>)>,
    /// For a patch with symbols, `roots` with their overrides in file order ([`in_file_order`]).
    listed: Option<Vec<Arc<Node>>>,
    /// The ids of the locked objects and all they hold.
    ids: HashSet<NodeId>,
    threads: HashSet<Vec<NodeId>>,
}

impl Locked {
    /// `symbols`: whether the patch sends art for symbols.
    fn of(doc: &Document, symbols: bool) -> Self {
        fn collect(doc: &Document, parent: Option<NodeId>, roots: &mut Vec<(Option<NodeId>, Arc<Node>)>) {
            for child in doc.children(parent).into_iter().flatten() {
                if child.locked {
                    roots.push((parent, child.clone()));
                } else if child.children().is_some() {
                    collect(doc, Some(child.id), roots);
                }
            }
        }
        let mut roots = Vec::new();
        collect(doc, None, &mut roots);
        let mut ids = HashSet::new();
        for (_, root) in &roots {
            root.walk(&mut |n| {
                ids.insert(n.id);
            });
        }
        let threads = Self::threads(doc, &ids);
        let listed = symbols.then(|| in_file_order(doc, roots.iter().map(|(_, root)| root.clone()).collect()));
        Locked { roots, listed, ids, threads }
    }

    /// The threads through any of `ids`, without the frames that are gone, which the document still
    /// lists until it settles.
    fn threads(doc: &Document, ids: &HashSet<NodeId>) -> HashSet<Vec<NodeId>> {
        let threads = doc.text_threads.iter().filter(|thread| thread.iter().any(|id| ids.contains(id)));
        threads.map(|thread| thread.iter().copied().filter(|id| super::threads::is_frame(doc, *id)).collect()).collect()
    }

    /// Puts the clipping path of each locked clip that was sent back, which the patch has on top, where
    /// it lay among the same members. Not in the clips that `orders` lists: [`Self::check`] refuses
    /// another order of theirs.
    fn keep_clipping_path_places(&self, doc: &mut Document, orders: &[(Option<NodeId>, Vec<NodeId>)]) -> Result<()> {
        let ordered: HashSet<NodeId> = orders.iter().filter_map(|(parent, _)| *parent).collect();
        let places = |n: &Node| n.children().into_iter().flatten().map(|c| c.id).collect::<Vec<_>>();
        let mut moved = vec![];
        for (_, root) in &self.roots {
            if doc.node(root.id).is_none_or(|now| std::ptr::eq(now, &**root)) {
                continue;
            }
            root.walk(&mut |was| {
                let Some(path) = was.clipping_path().filter(|_| !ordered.contains(&was.id)).map(|c| c.id) else { return };
                let Some(now) = doc.node(was.id).filter(|now| now.clipping_path().is_some_and(|c| c.id == path)) else { return };
                let (before, after) = (places(was), places(now));
                if before != after && before.iter().filter(|id| **id != path).eq(after.iter().filter(|id| **id != path)) {
                    moved.push((was.id, before));
                }
            });
        }
        for (clip, members) in moved {
            order(doc, Some(clip), &members)?;
        }
        Ok(())
    }

    /// Refuses a patch that changed locked art, moved it out of its layer or group, removed it, put
    /// anything in it or changed a thread that runs through it. Where it stacks among the objects
    /// around it is theirs too: moving an unlocked object over it is an edit of that object.
    /// `ordered`: the objects whose children the patch lists in `order`.
    fn check(&self, doc: &Document, ordered: impl Iterator<Item = NodeId>) -> Result<()> {
        // A clip sent back has its clipping path on top, wherever it was. An order that moves it is a
        // change, which the comparison below does not see.
        let ordered: HashSet<NodeId> = ordered.filter(|id| self.ids.contains(id)).collect();
        let order_of = |n: &Node| n.children().map(|c| c.iter().map(|c| c.id).collect::<Vec<_>>());
        let mut reordered = None;
        for (_, root) in self.roots.iter().filter(|_| !ordered.is_empty()) {
            root.walk(&mut |was| {
                if ordered.contains(&was.id) && doc.node(was.id).and_then(order_of) != order_of(was) {
                    reordered = Some(was.id);
                }
            });
        }
        if let Some(id) = reordered {
            return Err(bad(CMD, format!("order: object {} is locked", id.0)));
        }
        let placed = |node: &Node| {
            let mut node = unflagged(node);
            node.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
            node
        };
        let locked = |id: NodeId| bad(CMD, format!("object {} is locked", id.0));
        // The locked objects that are not the same nodes as before: before and now.
        let (mut before, mut now) = (vec![], vec![]);
        for (k, (parent, was)) in self.roots.iter().enumerate() {
            let there = doc.node(was.id).filter(|_| doc.parent_of(was.id) == *parent).ok_or_else(|| locked(was.id))?;
            if !std::ptr::eq(there, &**was) {
                before.push(self.listed.as_ref().and_then(|listed| listed.get(k)).unwrap_or(was));
                now.push(Arc::new(there.clone()));
            }
        }
        // An override goes on naming its object where the symbol's new art moved its clipping path.
        if self.listed.is_some() {
            now = in_file_order(doc, now);
        }
        for (was, now) in before.into_iter().zip(&now) {
            if placed(now) != placed(was) {
                return Err(locked(was.id));
            }
        }
        if Self::threads(doc, &self.ids) != self.threads {
            return Err(bad(CMD, "threads: a locked frame's thread can't change"));
        }
        Ok(())
    }
}

/// `nodes`, art of `doc`, with the overrides of the dynamic symbol instances in them in file order
/// ([`Document::overrides_to_file_order`]). The art of each symbol is read once for all of them.
fn in_file_order(doc: &Document, nodes: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
    let mut all = Node::group(NodeId(0), nodes);
    doc.overrides_to_file_order(&mut all);
    all.children_mut().map(std::mem::take).unwrap_or_default()
}

/// `node` with its own and its contents' Lock and Show flags set aside.
fn unflagged(node: &Node) -> Node {
    let mut node = Node { locked: false, visible: true, ..node.clone() };
    for child in node.children_mut().into_iter().flatten() {
        *child = Arc::new(unflagged(child));
    }
    node
}

/// `node` without the cached layout of the type in it, its opacity-mask art included.
fn without_layout(node: &Node) -> Node {
    let mut node = node.clone();
    if let NodeKind::Text(text) = &mut node.kind {
        text.cached_bounds = None;
        text.cached_baselines.clear();
        text.cached_ink = None;
        text.cached_fit = None;
    }
    if let Some(mask) = node.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
        mask.art = Arc::new(without_layout(&mask.art));
    }
    for child in node.children_mut().into_iter().flatten() {
        *child = Arc::new(without_layout(child));
    }
    node
}

/// The object `parent` names, with `fresh` the ids of the inserts so far; `None`: the layer list.
fn resolve(parent: Parent, fresh: &[Option<NodeId>]) -> Result<Option<NodeId>> {
    match parent {
        Parent::Layers => Ok(None),
        Parent::Old(id) => Ok(Some(id)),
        Parent::New(k) => fresh.get(k).copied().flatten().map(Some).ok_or_else(|| bad(CMD, "{new: k} must name an earlier insert")),
    }
}

impl From<&Slot> for Parent {
    fn from(slot: &Slot) -> Self {
        match slot {
            Slot::Old(id) => Parent::Old(*id),
            Slot::New(k) => Parent::New(*k),
        }
    }
}

/// A patch while an interaction (a drag, a dialog's preview) is in progress applies beneath it:
/// to the document the interaction started from, so its next preview keeps the patch, and to the
/// preview shown now. What the interaction changed wins: the patch leaves out the objects whose
/// node it changed and the parents whose children it changed. It records no undo step of its own:
/// undoing the interaction goes back to the document with the patch. A tool's drag that names points
/// of a path, a mesh or a blend's spine by number ends when the patch numbers them anew
/// ([`drag_numbers`]). It is canceled, unless it joined an interaction that still shows a caller's preview, which
/// stays open.
/// Returns the new ids, and what it left out, with what's in `keep`.
fn beneath_interaction(s: &mut Session, ops: &mut Ops, mut keep: Touched) -> Result<(Vec<Option<u64>>, Skipped)> {
    let st = s.doc_mut()?;
    let Some(it) = st.interaction.as_mut() else {
        return Err(bad(CMD, "no interaction in progress"));
    };
    keep.changes(&it.doc, &st.doc);
    let skipped = leave_out(ops, &keep, &st.doc, &it.doc);
    // Replayed, the patch runs before the interaction, which changes what it left out again:
    let journaled = keep.to_json();
    if ops.changes_nothing(&it.doc) {
        s.note_journal("keep", journaled);
        return Ok((Vec::new(), skipped));
    }
    // A preview that Real-time Drawing off holds back leaves both the same document, which marks
    // it as pending: they stay one.
    let shared = Arc::ptr_eq(&it.doc, &st.doc);
    // Start above both counters when the patch allocates art IDs. Otherwise keep the baseline
    // counter so the next preview and journal replay allocate the same IDs.
    let next = it.doc.peek_next_id().max(st.doc.peek_next_id());
    let mut base = it.doc.clone();
    Arc::make_mut(&mut base).clear_checked_templates();
    if ops.allocates_art_ids() {
        Arc::make_mut(&mut base).reserve_ids(next);
    }
    Arc::make_mut(&mut base).clear_clipping_records();
    let ids = apply(Arc::make_mut(&mut base), ops)?;
    // Both settle as an edit does: what follows art follows the patch.
    let mut inline = st.inline_resolved.clone();
    let mut wrap_warnings = vec![];
    let mut settle = |doc: &mut Arc<Document>, before: &Document, before_sel: &Selection| -> Result<Selection> {
        let mut selection = before_sel.clone();
        let edit = Edit {
            before,
            before_sel,
            trimmed: None,
            mesh_effect: MeshEffect::None,
            placed_backdrops: &HashSet::new(),
            held_keys: None,
            keep_peer_profiles: false,
        };
        let settled = crate::session::settle(doc, &mut selection, &edit, st.global_edit.as_ref(), inline.as_ref(), &|_, _| Ok(()))?;
        inline = settled.inline;
        wrap_warnings.extend(settled.wrap_warnings);
        Arc::make_mut(doc).clear_clipping_records();
        Ok(selection)
    };
    let mut base_selection = settle(&mut base, &it.doc, &it.selection)?;
    // A tool's drag leaves alone what the patch hid or locked, as it does after a command.
    let follows_tool = it.follows_tool();
    if follows_tool {
        base_selection = drag_selection(&base_selection, &base);
    }
    let (preview, selection) = if shared {
        let selection = if follows_tool { drag_selection(&st.selection, &base) } else { st.selection.clone() };
        (base.clone(), selection)
    } else {
        let mut preview = st.doc.clone();
        Arc::make_mut(&mut preview).clear_checked_templates();
        Arc::make_mut(&mut preview).reserve_ids(next);
        if apply(Arc::make_mut(&mut preview), ops)? != ids {
            return Err(bad(CMD, "the interaction's preview gave the new objects other ids"));
        }
        // The same links in both documents too, so that a canceled interaction keeps them.
        super::links::share_new_links(Arc::make_mut(&mut preview), &base, &it.doc);
        let selection = settle(&mut preview, &st.doc, &st.selection)?;
        (preview, selection)
    };
    // The patch changes the state the previous step left, so its undo takes the patch's swatch
    // edits along:
    let swatch_edits = crate::swatch_state::changes(&it.doc, &base, None);
    let (began, dragged) = (std::mem::replace(&mut it.doc, base), it.selection.clone());
    if follows_tool {
        it.tool_start_doc.get_or_insert_with(|| began.clone());
    }
    // What was gathered from the base, such as the snap targets of a drag, is gathered again.
    it.revision = st.revision + 1;
    st.history.join_swatch_edits(swatch_edits);
    // The same snapshot while it's unchanged: a canceled interaction is known by it.
    if *it.selection != base_selection {
        it.selection = Arc::new(base_selection);
    }
    it.move_box = std::sync::OnceLock::new();
    // Filter the queued preview now. The session refreshes a shown preview if the patch changed its inputs.
    if it.preview_queued {
        drop_lost_targets(it, &began, &dragged);
        it.keep_preview_on_canvas();
    }
    st.doc = preview;
    st.selection = selection;
    st.selection.prune(&st.doc);
    st.leave_isolation_if_gone();
    // An edit: what was undone before it would bring back a document without it. Canceling an open
    // undo group brings that back only with the group's own step, before which there was no patch.
    if st.undo_group.as_ref().is_some_and(|group| group.has_undo_step(&st.history)) {
        st.clear_redo();
    } else {
        st.history.clear_redo(None);
        // The layer target that only those steps could bring back for Reselect goes with them.
        if let Some(last) = &mut st.last_selection_cmd {
            last.undone_target = None;
        }
    }
    st.inline_resolved = inline;
    st.revision += 1;
    st.note_edit_after_entry(&began);
    wrap_warnings.into_iter().for_each(|warning| s.note_settled_warning(warning));
    s.clear_deferred_overlay_cache();
    let open = s.active().and_then(|st| st.interaction.as_ref());
    let numbers = open.map_or(DragNumbers::Hold, |it| drag_numbers(&*s.tool, s.tool_drag, it, &began, &dragged, &it.doc, true));
    match numbers {
        DragNumbers::Hold => {}
        DragNumbers::Moved => s.cancel_interaction()?,
        DragNumbers::MovedUnderCaller => s.leave_joined_interaction(),
    }
    s.note_journal("keep", journaled);
    Ok((ids, skipped))
}

/// Leaves what's in `touched` out of `ops`, for `doc`, the document it applies to; `base` is
/// the one an interaction started from, or `doc` without one. Returns what it left out.
fn leave_out(ops: &mut Ops, touched: &Touched, doc: &Document, base: &Document) -> Skipped {
    let patterns = ops.patterns.extract_if(.., |entry| touched.patterns.contains(&entry.name)).map(|entry| entry.name).collect();
    let symbols = ops.symbols.extract_if(.., |(name, _)| touched.symbols.contains(name)).map(|(name, _)| name).collect();
    // A remove, and a replace with children, also write over all the object holds.
    let stale = |id: &NodeId, whole: bool| touched.nodes.contains(id) || whole && doc.node(*id).is_some_and(|node| touched.holds(node));
    let kept: Vec<NodeId> = ops.remove.extract_if(.., |id| stale(id, true)).collect();
    let mut objects: Vec<u64> = kept.iter().map(|id| id.0).collect();
    let unreplaced: Vec<(Node, bool)> = ops.replaces.extract_if(.., |(node, keep)| stale(&node.id, !*keep)).collect();
    objects.extend(unreplaced.iter().map(|(node, _)| node.id.0));
    // The lists that keep their children: those that changed, one that keeps an object the patch
    // would have removed, by itself or by replacing the parent with what it holds, and, below,
    // those of a left-out order and of what it lists. New objects the patch put there go on top.
    let list = |id: Option<NodeId>| id.map_or(Parent::Layers, Parent::Old);
    let mut kept_lists: HashSet<Parent> = touched.lists.iter().map(|id| list(*id)).collect();
    kept_lists.extend(kept.iter().filter(|id| doc.node(**id).is_some()).map(|id| list(doc.parent_of(*id))));
    kept_lists.extend(unreplaced.iter().filter(|(_, keep)| !*keep).map(|(node, _)| Parent::Old(node.id)));
    // A container only the interaction's preview has takes no inserts and no order, and nothing
    // goes in that names an insert left out.
    let is_gone = |parent: &Parent| matches!(parent, Parent::Old(id) if base.node(*id).is_none() && doc.node(*id).is_some());
    for (k, (parent, ..)) in ops.inserts.iter().enumerate() {
        if is_gone(parent) || matches!(parent, Parent::New(p) if ops.dropped.contains(p)) {
            ops.dropped.insert(k);
        }
    }
    let dropped = &ops.dropped;
    let is_dropped = |slot: &Slot| matches!(slot, Slot::New(k) if dropped.contains(k));
    let is_deleted = |slot: &Slot| matches!(slot, Slot::Old(id) if touched.nodes.contains(id) && doc.node(*id).is_none());
    let inserts = &ops.inserts;
    let list_of = |slot: &Slot| match slot {
        Slot::Old(id) => doc.node(*id).map(|_| list(doc.parent_of(*id))),
        Slot::New(k) => inserts.get(*k).map(|insert| insert.0),
    };
    // An order is left out where it writes a kept list: its own, or one it takes an object out of.
    let conflicts = |(parent, slots): &(Parent, Vec<Slot>), kept_lists: &HashSet<Parent>| {
        kept_lists.contains(parent)
            || is_gone(parent)
            || matches!(parent, Parent::New(k) if dropped.contains(k))
            || slots.iter().any(|slot| {
                is_deleted(slot) || is_dropped(slot) || matches!(slot, Slot::Old(_) if list_of(slot).is_some_and(|l| kept_lists.contains(&l)))
            })
    };
    let mut unordered: Vec<(Parent, Vec<Slot>)> = Vec::new();
    loop {
        let left: Vec<(Parent, Vec<Slot>)> = ops.orders.extract_if(.., |order| conflicts(order, &kept_lists)).collect();
        if left.is_empty() {
            break;
        }
        // It moves nothing, so its list and those its objects would have left keep them:
        for (parent, slots) in &left {
            kept_lists.insert(*parent);
            kept_lists.extend(slots.iter().filter_map(list_of));
        }
        unordered.extend(left);
    }
    objects.extend(unordered.iter().filter_map(|(parent, _)| match parent {
        Parent::Old(id) => Some(id.0),
        _ => None,
    }));
    let layers = unordered.iter().any(|(parent, _)| *parent == Parent::Layers);
    // A thread changes the stories of its frames and of the threads they leave: it is left out
    // when one of those frames changed, or it names an insert left out.
    let changed =
        |id: &NodeId| touched.nodes.contains(id) || doc.text_threads.iter().any(|t| t.contains(id) && t.iter().any(|f| touched.nodes.contains(f)));
    let unthreaded: Vec<Vec<Slot>> =
        ops.threads.extract_if(.., |slots| slots.iter().any(|slot| is_dropped(slot) || matches!(slot, Slot::Old(id) if changed(id)))).collect();
    objects.extend(unthreaded.iter().flatten().filter_map(|slot| match slot {
        Slot::Old(id) => Some(id.0),
        Slot::New(_) => None,
    }));
    // An insert into a kept list, or one a left-out order placed, goes on top: its index was
    // counted among children that are no longer there.
    let placed: HashSet<usize> =
        unordered.iter().flat_map(|(_, slots)| slots).filter_map(|slot| if let Slot::New(k) = slot { Some(*k) } else { None }).collect();
    for (k, insert) in ops.inserts.iter_mut().enumerate() {
        if placed.contains(&k) || kept_lists.contains(&insert.0) {
            insert.1 = None;
        }
    }
    let mut inserts: Vec<usize> = ops.dropped.iter().copied().collect();
    inserts.sort_unstable();
    Skipped { objects, layers, inserts, patterns, symbols }
}

/// What changed between two versions of a document, as `document.patch`'s `keep` takes it: for a
/// caller whose copy of the document is `before`, to leave out of its patch what others changed
/// since.
pub fn changes_between(before: &Document, now: &Document) -> Value {
    let mut touched = Touched::default();
    touched.changes(before, now);
    touched.to_json()
}

/// The containers whose child lists differ between the two documents.
pub(crate) fn changed_child_lists(before: &Document, now: &Document) -> impl Iterator<Item = NodeId> {
    let mut touched = Touched::default();
    touched.changes(before, now);
    touched.lists.into_iter().flatten()
}

/// What changed between two versions of a document: the nodes that are not the same, or gone
/// (a container's own fields count, its children are its child list), the parents (`None`: the
/// layer list) whose children are not the same, or gone, and the patterns and symbols that are
/// not the same.
#[derive(Default)]
struct Touched {
    nodes: HashSet<NodeId>,
    lists: HashSet<Option<NodeId>>,
    patterns: BTreeSet<String>,
    symbols: BTreeSet<String>,
}

impl Touched {
    /// As `keep` takes it: `{objects, lists, patterns, symbols}`, sorted.
    fn to_json(&self) -> Value {
        let mut objects: Vec<u64> = self.nodes.iter().map(|id| id.0).collect();
        let mut lists: Vec<Option<u64>> = self.lists.iter().map(|id| id.map(|id| id.0)).collect();
        objects.sort_unstable();
        lists.sort_unstable();
        json!({ "objects": objects, "lists": lists, "patterns": self.patterns, "symbols": self.symbols })
    }

    /// `keep`'s `{objects, lists, patterns, symbols}`.
    fn parse(keep: &Value) -> Result<Self> {
        if !keep.is_object() {
            return Err(bad(CMD, "keep must be an object: {objects, lists, patterns, symbols}"));
        }
        let nodes = list(keep, "objects")?.iter().map(|v| node_id(v, "keep objects")).collect::<Result<_>>()?;
        let lists =
            list(keep, "lists")?.iter().map(|v| if v.is_null() { Ok(None) } else { node_id(v, "keep lists").map(Some) }).collect::<Result<_>>()?;
        let names = |key| -> Result<BTreeSet<String>> {
            list(keep, key)?.iter().map(|v| v.as_str().map(str::to_owned).ok_or_else(|| bad(CMD, format!("keep {key}: names are strings")))).collect()
        };
        Ok(Self { nodes, lists, patterns: names("patterns")?, symbols: names("symbols")? })
    }

    /// Adds what changed from `before` to `now`.
    fn changes(&mut self, before: &Document, now: &Document) {
        let mut left = vec![];
        self.children(None, &before.layers, &now.layers, &mut left);
        // What left a list moved, and counts where it went, compared with what it is there, or is
        // gone, and what it held is looked at the same way:
        while let Some(old) = left.pop() {
            match now.node(old.id) {
                Some(moved) => self.node(old, moved, &mut left),
                None => {
                    self.nodes.insert(old.id);
                    if let Some(children) = old.children() {
                        self.lists.insert(Some(old.id));
                        left.extend(children);
                    }
                }
            }
        }
        self.patterns.extend(now.changed_patterns(before));
        self.symbols.extend(now.changed_symbols(before));
    }

    /// Adds what changed from `before` to `now`, the children of `parent`, and collects in `left`
    /// what left them.
    fn children<'a>(&mut self, parent: Option<NodeId>, before: &'a [Arc<Node>], now: &[Arc<Node>], left: &mut Vec<&'a Arc<Node>>) {
        if !before.iter().map(|n| n.id).eq(now.iter().map(|n| n.id)) {
            self.lists.insert(parent);
        }
        let mut by_id: HashMap<NodeId, &Arc<Node>> = before.iter().map(|n| (n.id, n)).collect();
        for node in now {
            match by_id.remove(&node.id) {
                Some(old) => self.node(old, node, left),
                None => {
                    self.nodes.insert(node.id);
                }
            }
        }
        left.extend(by_id.into_values());
    }

    /// Adds what changed from `old` to `node`, the same object, and collects in `left` what left
    /// its children.
    fn node<'a>(&mut self, old: &'a Arc<Node>, node: &Node, left: &mut Vec<&'a Arc<Node>>) {
        if std::ptr::eq(&**old, node) {
            return;
        }
        match (old.children(), node.children()) {
            (Some(a), Some(b)) => {
                if without_children(old) != without_children(node) {
                    self.nodes.insert(node.id);
                }
                self.children(Some(node.id), a, b, left);
            }
            // A container that is one no more lost what it held:
            (Some(children), None) => {
                self.nodes.insert(node.id);
                self.lists.insert(Some(node.id));
                left.extend(children);
            }
            _ => {
                self.nodes.insert(node.id);
            }
        }
    }

    /// Whether `node`, or anything it holds, changed.
    fn holds(&self, node: &Node) -> bool {
        node.try_walk(&mut |n| match self.nodes.contains(&n.id) || self.lists.contains(&Some(n.id)) {
            true => ControlFlow::Break(()),
            false => ControlFlow::Continue(()),
        })
        .is_break()
    }
}

/// A container's own fields: `node` with no children.
fn without_children(node: &Node) -> Node {
    let mut node = node.clone();
    if let Some(children) = node.children_mut() {
        children.clear();
    }
    node
}

fn list<'a>(p: &'a Value, key: &str) -> Result<&'a [Value]> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(a)) => Ok(a),
        Some(_) => Err(bad(CMD, format!("{key} must be an array"))),
    }
}

fn node_id(v: &Value, key: &str) -> Result<NodeId> {
    v.as_u64().map(NodeId).ok_or_else(|| bad(CMD, format!("{key}: object ids are non-negative integers")))
}

/// An entry's `parent`: an object's id, `null` for the layer list, or `{new: k}` for the k-th
/// insert, one of the first `inserts`.
fn parent(entry: &Value, inserts: usize) -> Result<Parent> {
    match entry.get("parent") {
        None | Some(Value::Null) => Ok(Parent::Layers),
        Some(v) => match v.get("new") {
            Some(k) => k
                .as_u64()
                .and_then(|k| usize::try_from(k).ok())
                .filter(|k| *k < inserts)
                .map(Parent::New)
                .ok_or_else(|| bad(CMD, "parent {new: k} must name an earlier insert")),
            None => node_id(v, "parent").map(Parent::Old),
        },
    }
}

/// An entry's `name`.
fn name(entry: &Value, key: &str) -> Result<String> {
    entry.get("name").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| bad(CMD, format!("{key}: each entry needs a name")))
}

/// `[x, y, width, height]` as a rectangle, its numbers finite and its size above 0.
fn rect(v: &Value) -> Option<Rect> {
    let [x, y, w, h] = v.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?.try_into().ok()?;
    // The far edges as they add up, which can round to the near ones:
    let (x1, y1) = (x + w, y + h);
    ([x, y, x1, y1].iter().all(|n| n.is_finite()) && x1 > x && y1 > y).then(|| Rect::new(x, y, x1, y1))
}

/// An object from the client, its values kept within their ranges as a file's are. Settings of a
/// Mockup or a distortion of an image that can't be used are an error, and so are matched points of a
/// blend that can't be read, where a file opens without them. The JSON holds each clip's clipping
/// path first, as `document.node` gives it; it goes back on top, marked.
fn parse_node(json: Value, key: &str) -> Result<Node> {
    let (node, lost) = vectorcraft_doc::lost::counting(|| Node::from_value(json));
    let mut node = node.map_err(|e| bad(CMD, format!("{key}: {e}")))?;
    let unusable = [
        (lost.mockups, "the settings of a Mockup"),
        (lost.distortions, "the distortion of an image"),
        (lost.blends, "the matched points of a blend"),
    ];
    if let Some((_, what)) = unusable.iter().find(|(count, _)| *count > 0) {
        return Err(bad(CMD, format!("{key}: {what} can't be used")));
    }
    node.keep_values_in_range();
    node.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    Ok(node)
}

/// Whether `n` is a blend with an explicit start.
fn has_starts(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Blend { spec, .. } if spec.starts.iter().any(Option::is_some))
}

/// The explicit starts of the blends in `numbered`, each with its keys as those starts number them,
/// keep their members after the order lists moved those within a key.
fn follow_orders(doc: &mut Document, numbered: &[(NodeId, Vec<Arc<Node>>)]) {
    for (id, keys) in numbered {
        let Some(NodeKind::Blend { children, spec }) = doc.node(*id).map(|n| &n.kind) else { continue };
        let mut starts = spec.starts.clone();
        for (start, (before, after)) in starts.iter_mut().zip(keys.iter().zip(children)) {
            if let Some(s) = start
                && before.id == after.id
                && !Arc::ptr_eq(before, after)
                && let Ok(moved) = u32::try_from(vectorcraft_doc::blend::reordered_start(before, after, *s as usize))
            {
                *s = moved;
            }
        }
        if starts != spec.starts
            && let Some(NodeKind::Blend { spec, .. }) = doc.node_mut(*id).map(|n| &mut n.kind)
        {
            spec.starts = starts;
        }
        doc.numbered_starts.push(*id);
    }
}

/// Whether `node` or anything it holds has opacity-mask art.
fn holds_mask_art(node: &Node) -> bool {
    let mut found = false;
    node.walk(&mut |n| found |= n.extras().mask.is_some());
    found
}

/// The key a container kind keeps its children under, from the kind's JSON.
fn children_key(kind: &Value) -> Option<&'static str> {
    match kind.get("type")?.as_str()? {
        "layer" | "group" | "compound" | "blend" | "intertwine" => Some("children"),
        "envelope" => Some("content"),
        "repeat" => Some("source"),
        _ => None,
    }
}

/// Whether `node` is a container sent without its children, which keeps the ones it has.
fn keeps_children(node: &Value) -> bool {
    let kind = &node["kind"];
    children_key(kind).is_some_and(|key| kind.get(key).is_none())
}

/// `node` with an empty children list where it has none, so it parses; the kept children go in
/// after.
fn with_empty_children(node: &Value, keep: bool) -> Value {
    let mut node = node.clone();
    if keep
        && let Some(key) = children_key(&node["kind"])
        && let Some(kind) = node.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(key.into(), json!([]));
    }
    node
}

/// Checks the children of `parents` (`None`: the layer list), which the patch wrote: the layer list
/// holds layers, which go nowhere else but in layers, a compound path draws its paths alone, a
/// Repeater's last object is its boundary, and ruler guides are a layer's. They stay above its art,
/// as with [`Document::insert`].
fn settle_lists(doc: &mut Document, parents: HashSet<Option<NodeId>>) -> Result<()> {
    for parent in parents {
        let node = parent.and_then(|id| doc.node(id));
        let in_layer = node.is_some_and(Node::is_layer);
        let in_compound = node.is_some_and(|node| matches!(node.kind, NodeKind::Compound { .. }));
        if let Some(NodeKind::Repeat(repeat)) = node.map(|node| &node.kind)
            && let Some(boundary) = repeat.boundary()
            && !vectorcraft_doc::repeater::can_bound(boundary)
        {
            return Err(bad(
                CMD,
                format!("object {}: a Repeater's last object is its boundary, a path, compound path, text object or image", boundary.id),
            ));
        }
        let children = doc.children(parent).map(Vec::as_slice).unwrap_or_default();
        for child in children {
            let refused = match &child.kind {
                NodeKind::Layer { .. } if parent.is_some() && !in_layer => "a layer goes only in the layer list or in a layer",
                NodeKind::Layer { .. } => continue,
                _ if parent.is_none() => "only layers go in the layer list (parent null)",
                NodeKind::RulerGuide { .. } if !in_layer => "a ruler guide goes only in a layer",
                NodeKind::Path { .. } => continue,
                _ if in_compound => "only paths go in a compound path",
                _ => continue,
            };
            return Err(bad(CMD, format!("object {}: {refused}", child.id)));
        }
        if children[..Node::guide_run_start(children)].iter().any(|child| child.is_ruler_guide()) {
            doc.children_mut(parent).map_err(|e| bad(CMD, e.to_string()))?.sort_by_key(|child| child.is_ruler_guide());
        }
    }
    Ok(())
}

fn replace(doc: &mut Document, mut node: Node, keep: bool) -> Result<()> {
    let id = node.id;
    // Sent with its children, it holds only objects it held: objects from elsewhere move in with
    // `order`, new ones come in with `insert`, so no id is in the document twice.
    if !keep
        && let Some(children) = node.children()
        && let Some(old) = doc.node(id)
    {
        let mut held = HashSet::new();
        old.walk(&mut |n| {
            held.insert(n.id);
        });
        held.remove(&id);
        let mut stray = None;
        for child in children {
            child.walk(&mut |n| {
                if !held.remove(&n.id) {
                    stray.get_or_insert(n.id);
                }
            });
        }
        if let Some(stray) = stray {
            return Err(bad(CMD, format!("replace: object {stray} isn't in {id}: move it there with order, or insert it")));
        }
    }
    number_replacement_spines(doc, &mut node);
    doc.note_links(&node);
    let old = doc.node_mut(id).ok_or_else(|| bad(CMD, format!("replace: no object {id}")))?;
    if keep {
        let kept = old.children_mut().map(std::mem::take).unwrap_or_default();
        match node.children_mut() {
            Some(children) => *children = kept,
            None if kept.is_empty() => {}
            None => return Err(bad(CMD, format!("replace: object {id} has children and its new kind can't hold them"))),
        }
    }
    // JSON leaves out the mark of a clipping path that is not a plain path.
    node.set_clipping_path(old.is_clipping_path());
    // Each clip sent with another of its members as its clipping path clips by that one from now on.
    let chosen = if keep { vec![] } else { chosen_clipping_paths(old, &node) };
    *old = node;
    doc.clipping_replacements.extend(chosen);
    Ok(())
}

/// The clips in `node`, itself included, that have another clipping path than in `old`: that path
/// before and now.
fn chosen_clipping_paths(old: &Node, node: &Node) -> Vec<(NodeId, NodeId)> {
    let mut before = HashMap::new();
    old.walk(&mut |n| {
        if let Some(path) = n.clipping_path() {
            before.insert(n.id, path.id);
        }
    });
    let mut chosen = vec![];
    if before.is_empty() {
        return chosen;
    }
    node.walk(&mut |n| {
        if let Some(now) = n.clipping_path()
            && let Some(was) = before.get(&n.id)
            && *was != now.id
        {
            chosen.push((*was, now.id));
        }
    });
    chosen
}

/// Keep each replacement blend's numbering when `no_spine` matches and its first stored subpath is the same, or the
/// same moved as a whole.
fn number_replacement_spines(doc: &Document, node: &mut Node) {
    if let NodeKind::Blend { spec, .. } = &mut node.kind
        && let Some(NodeKind::Blend { spec: was, .. }) = doc.node(node.id).map(|old| &old.kind)
    {
        let first = spec.spine.as_ref().and_then(|path| path.subpaths.get(..1)).unwrap_or_default();
        let old_first = was.spine.as_ref().and_then(|path| path.subpaths.get(..1)).unwrap_or_default();
        if spec.no_spine == was.no_spine && moved_whole(old_first, first) {
            spec.spine_numbering = was.spine_numbering;
        } else {
            spec.renumber_spine();
        }
    }
    if let Some(children) = node.children_mut() {
        for child in children.iter_mut().filter(|child| child.children().is_some()) {
            number_replacement_spines(doc, Arc::make_mut(child));
        }
    }
}

/// Moves each object an order lists into its parent, where it's elsewhere.
fn gather(doc: &mut Document, orders: &[(Option<NodeId>, Vec<NodeId>)]) -> Result<()> {
    let mut moves = Vec::new();
    for (parent, slots) in orders {
        doc.children(*parent).ok_or_else(|| bad(CMD, "order: the parent holds no objects"))?;
        moves.extend(slots.iter().map(|id| (*parent, *id)));
    }
    // A move into what the object holds waits for the moves that take that out of it first, as
    // when two groups swap nesting; one that can't ever happen is a cycle.
    while !moves.is_empty() {
        let count = moves.len();
        let mut waiting = Vec::new();
        for (parent, id) in moves {
            if doc.node(id).is_none() {
                return Err(bad(CMD, format!("order: no object {id}")));
            }
            if doc.parent_of(id) == parent {
                continue;
            }
            if parent.is_some_and(|p| doc.ancestry(p).is_some_and(|a| a.contains(&id))) {
                waiting.push((parent, id));
                continue;
            }
            doc.move_node(id, parent, usize::MAX).map_err(|e| bad(CMD, format!("order: {e}")))?;
        }
        if waiting.len() == count {
            return Err(bad(CMD, "order: an object can't go into itself"));
        }
        moves = waiting;
    }
    Ok(())
}

/// Makes `parent`'s children exactly `slots`, gathered there.
fn order(doc: &mut Document, parent: Option<NodeId>, slots: &[NodeId]) -> Result<()> {
    let children = doc.children_mut(parent).map_err(|e| bad(CMD, format!("order: {e}")))?;
    let mut by_id: HashMap<NodeId, Arc<Node>> = std::mem::take(children).into_iter().map(|c| (c.id, c)).collect();
    let mut ordered = Vec::with_capacity(slots.len());
    for id in slots {
        ordered.push(by_id.remove(id).ok_or_else(|| bad(CMD, format!("order: object {id} is listed twice")))?);
    }
    if let Some(id) = by_id.keys().next() {
        return Err(bad(CMD, format!("order: object {id} is in the parent but not listed: remove or move it in the same patch")));
    }
    *children = ordered;
    Ok(())
}
