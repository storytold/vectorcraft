//! `document.patch`: many node-level changes as one undo step, in the document's own JSON (the
//! form `document.node` returns). For callers that keep their own copy of the art and write back
//! what changed, such as scripts, where one command per change would not scale.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageBlob, Node, NodeId, NodeKind};
use vectorcraft_geom::Rect;

use super::patterncmds::PatternOptions;
use super::{CommandSpec, bad, cmd, has_doc};
use crate::{Result, Session};

pub(crate) const CMD: &str = "document.patch";

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "document.patch",
        "Patch Document",
        [],
        None,
        "{label?: undo step name (default \"Edit\"), extend?: true adds to the newest undo step instead of recording one (for a caller whose last edit that step is; with none, it records one), remove?: [ids], replace?: [object JSON with its id (a container sent without its children keeps them; one sent with them holds only objects it held, in any order)], insert?: [{parent: id|null|{new: k} (null: the layer list; {new: k}: the k-th insert, an earlier one), index?: position among the parent's children (bottom first; default: on top), node: object JSON as document.node returns it (its ids are replaced with new ones)}], order?: [{parent: id|null|{new: k}, children: [id|{new: k}]}] (the parent's children become exactly these, bottom first; listed objects from elsewhere move here; {new: k} places the k-th insert), threads?: [[id|{new: k}]] (each list of frames, area type or type on a path, becomes one thread, in that order, which the threads they were in lose; a list of one frame takes it out of its thread; the stories flow again), keep?: {objects: [ids], lists: [parent id|null], patterns?: [names], symbols?: [names]} (what changed since the caller's copy of the document, which the patch leaves out, with the removes and the containers sent with their children that hold any of it), patterns?: [{name, tile?: [x, y, width, height], art?: [object JSON], tileType?: {type: grid|brickByRow|brickByColumn|hexByColumn|hexByRow, offset?: brick offset}, overlap?: {rightInFront?: bool, bottomInFront?: bool}, hSpacing?, vSpacing?, sizeTileToArt?: bool}] (a new pattern swatch, or an existing one's with what's given replaced and its other options kept; a tile given turns Size Tile to Art off), symbols?: [{name, art: object JSON}] (a new symbol, or an existing one's art, in the symbol's space, replaced: its instances keep their transforms), images?: [{mime: image/…, dataBase64}] (encoded images the objects show, each kept under its content key, img and the 64-bit FNV-1a hash of its bytes in 16 hex digits, which an image object's key names)} applied in that order, the images, patterns and symbols first, as one undo step; during an interaction (a drag) it applies beneath it, with no undo step of its own (label and extend don't apply), leaving out the objects, patterns and symbols the interaction changed too → {ids: [the new id of each insert], skipped?: [the objects left out, and the parents whose order it left out], skippedLayers?: true (it left out the layer list's order), skippedPatterns?: [names], skippedSymbols?: [names]}",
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
#[derive(Clone, Copy, PartialEq, Eq)]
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
    patterns: Vec<String>,
    symbols: Vec<String>,
}

fn patch(s: &mut Session, p: &Value) -> Result<Value> {
    let label = p.get("label").and_then(Value::as_str).unwrap_or("Edit").to_owned();
    let mut ops = parse(p)?;
    let keep = p.get("keep").map(Touched::parse).transpose()?;
    if s.in_interaction() {
        return beneath_interaction(s, &mut ops, keep.unwrap_or_default()).map(|(ids, skipped)| result(&ids, Some(skipped)));
    }
    let skipped = match keep {
        Some(keep) => Some(leave_out(&mut ops, &keep, &s.doc()?.doc)),
        None => None,
    };
    let extending = p.get("extend").and_then(Value::as_bool).unwrap_or(false) && s.extend_newest_undo_step();
    let ids = s.edit(&label, |doc, _| apply(doc, &ops));
    if extending {
        s.end_undo_group(false);
    }
    Ok(result(&ids?, skipped))
}

fn result(ids: &[u64], skipped: Option<Skipped>) -> Value {
    let mut result = json!({ "ids": ids });
    if let Some(skipped) = skipped {
        result["skipped"] = json!(skipped.objects);
        if skipped.layers {
            result["skippedLayers"] = json!(true);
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
    Ok(Ops { remove, inserts, replaces, orders, threads, patterns, symbols, images })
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
fn apply(doc: &mut Document, ops: &Ops) -> Result<Vec<u64>> {
    // Images, patterns and symbols first, so the objects can use the new ones:
    for image in &ops.images {
        doc.images.entry(image.content_key()).or_insert_with(|| image.clone());
    }
    for PatternEntry { name, tile, art, options } in &ops.patterns {
        super::patterncmds::set_pattern(doc, name, *tile, art.as_deref(), options).map_err(|e| bad(CMD, format!("patterns: {e}")))?;
    }
    for (name, art) in &ops.symbols {
        super::brushsym::set_symbol(doc, name, art).map_err(|e| bad(CMD, format!("symbols: {e}")))?;
    }
    doc.remove_many(&ops.remove).map_err(|e| bad(CMD, format!("remove: {e}")))?;
    // Before the inserts, so a container sent with its children keeps the new ones put in it.
    for (node, keep) in &ops.replaces {
        replace(doc, node.clone(), *keep)?;
    }
    // New objects get new ids and go in at once, an order list then puts them in their place.
    let mut fresh = Vec::with_capacity(ops.inserts.len());
    for (parent, index, node) in &ops.inserts {
        let parent = resolve(*parent, &fresh)?;
        check_place(doc, parent, node)?;
        let node = doc.reid(node);
        fresh.push(node.id);
        doc.insert(parent, index.unwrap_or(usize::MAX), node).map_err(|e| bad(CMD, format!("insert: {e}")))?;
    }
    // Text comes without its layout, which is a cache, so lay out what came:
    let mut written: Vec<NodeId> = ops.replaces.iter().map(|(node, _)| node.id).collect();
    written.extend(&fresh);
    super::typecmd::refresh_bounds_of(doc, &written);
    // What came need not be selected, which is all an edit's own check covers, and a clipping
    // group's bounds are its clip's: what was written is checked with all it holds, but for the
    // children a container sent without them keeps.
    let mut held = Vec::new();
    let whole = ops.replaces.iter().filter(|(_, keep)| !*keep).map(|(node, _)| node.id).chain(fresh.iter().copied());
    for node in whole.filter_map(|id| doc.node(id)) {
        node.walk(&mut |n| held.push(n.id));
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
    for (parent, slots) in &orders {
        gather(doc, *parent, slots)?;
    }
    for (parent, slots) in &orders {
        order(doc, *parent, slots)?;
    }
    if !ops.threads.is_empty() {
        let threads = ops
            .threads
            .iter()
            .map(|slots| slots.iter().map(|slot| resolve(Parent::from(slot), &fresh)?.ok_or_else(|| bad(CMD, "threads: no such object"))).collect())
            .collect::<Result<Vec<Vec<NodeId>>>>()?;
        super::threads::set_threads(doc, &threads).map_err(|e| bad(CMD, format!("threads: {e}")))?;
    }
    Ok(fresh.iter().map(|id| id.0).collect())
}

/// The object `parent` names, with `fresh` the ids of the inserts so far; `None`: the layer list.
fn resolve(parent: Parent, fresh: &[NodeId]) -> Result<Option<NodeId>> {
    match parent {
        Parent::Layers => Ok(None),
        Parent::Old(id) => Ok(Some(id)),
        Parent::New(k) => fresh.get(k).copied().map(Some).ok_or_else(|| bad(CMD, "{new: k} must name an earlier insert")),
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
/// undoing the interaction goes back to the document with the patch.
/// Returns the new ids, and what it left out, with what's in `keep`.
fn beneath_interaction(s: &mut Session, ops: &mut Ops, mut keep: Touched) -> Result<(Vec<u64>, Skipped)> {
    let st = s.doc_mut()?;
    let Some(it) = st.interaction.as_mut() else {
        return Err(bad(CMD, "no interaction in progress"));
    };
    keep.changes(&it.doc, &st.doc);
    let skipped = leave_out(ops, &keep, &st.doc);
    // A preview that Real-time Drawing off holds back leaves both the same document, which marks
    // it as pending: they stay one.
    let shared = Arc::ptr_eq(&it.doc, &st.doc);
    // The same new ids in both documents: both count on from the higher of their counters. Both
    // change, or neither.
    let next = it.doc.peek_next_id().max(st.doc.peek_next_id());
    let mut base = it.doc.clone();
    Arc::make_mut(&mut base).reserve_ids(next);
    let ids = apply(Arc::make_mut(&mut base), ops)?;
    // Both settle as an edit does: what follows art follows the patch.
    let (selection, mut inline) = (&st.selection, st.inline_resolved.clone());
    crate::session::settle(&mut base, &it.doc, selection, selection, st.global_edit.as_ref(), &mut inline)?;
    let preview = if shared {
        base.clone()
    } else {
        let mut preview = st.doc.clone();
        Arc::make_mut(&mut preview).reserve_ids(next);
        if apply(Arc::make_mut(&mut preview), ops)? != ids {
            return Err(bad(CMD, "the interaction's preview gave the new objects other ids"));
        }
        crate::session::settle(&mut preview, &st.doc, selection, selection, st.global_edit.as_ref(), &mut inline)?;
        preview
    };
    it.doc = base;
    st.doc = preview;
    st.selection.prune(&st.doc);
    st.inline_resolved = inline;
    st.revision += 1;
    Ok((ids, skipped))
}

/// Leaves what's in `touched` out of `ops`, for `doc`, the document it applies to. Returns what
/// it left out.
fn leave_out(ops: &mut Ops, touched: &Touched, doc: &Document) -> Skipped {
    let patterns = ops.patterns.extract_if(.., |entry| touched.patterns.contains(&entry.name)).map(|entry| entry.name).collect();
    let symbols = ops.symbols.extract_if(.., |(name, _)| touched.symbols.contains(name)).map(|(name, _)| name).collect();
    // A remove, and a replace with children, also write over all the object holds.
    let stale = |id: &NodeId, whole: bool| touched.nodes.contains(id) || whole && doc.node(*id).is_some_and(|node| touched.holds(node));
    let kept: Vec<NodeId> = ops.remove.extract_if(.., |id| stale(id, true)).collect();
    let mut objects: Vec<u64> = kept.iter().map(|id| id.0).collect();
    objects.extend(ops.replaces.extract_if(.., |(node, keep)| stale(&node.id, !*keep)).map(|(node, _)| node.id.0));
    // A parent whose children the interaction changed keeps them, and so does one that keeps an
    // object the patch would have removed; the new objects the patch placed there go on top
    // instead.
    let kept_in: HashSet<Option<NodeId>> = kept.iter().filter(|id| doc.node(**id).is_some()).map(|id| doc.parent_of(*id)).collect();
    let touches = |parent: &Parent| {
        let list = match parent {
            Parent::Layers => None,
            Parent::Old(id) => Some(*id),
            Parent::New(_) => return false,
        };
        touched.lists.contains(&list) || kept_in.contains(&list)
    };
    let mut unordered: Vec<(Parent, Vec<Slot>)> = ops.orders.extract_if(.., |(parent, _)| touches(parent)).collect();
    // An order left out moves nothing in, so the lists the objects it listed would have left keep
    // them too, the new ones' included:
    let mut done = 0;
    while done < unordered.len() {
        let from: HashSet<Option<NodeId>> = unordered[done..]
            .iter()
            .flat_map(|(_, slots)| slots)
            .filter_map(|slot| match slot {
                Slot::Old(id) => doc.node(*id).map(|_| doc.parent_of(*id)),
                Slot::New(k) => match ops.inserts.get(*k)?.0 {
                    Parent::Layers => Some(None),
                    Parent::Old(id) => Some(Some(id)),
                    Parent::New(_) => None,
                },
            })
            .collect();
        done = unordered.len();
        unordered.extend(ops.orders.extract_if(.., |(parent, _)| match parent {
            Parent::Layers => from.contains(&None),
            Parent::Old(id) => from.contains(&Some(*id)),
            Parent::New(_) => false,
        }));
    }
    objects.extend(unordered.iter().filter_map(|(parent, _)| match parent {
        Parent::Old(id) => Some(id.0),
        _ => None,
    }));
    let layers = unordered.iter().any(|(parent, _)| *parent == Parent::Layers);
    for slot in unordered.iter().flat_map(|(_, slots)| slots) {
        if let Slot::New(k) = slot
            && let Some(insert) = ops.inserts.get_mut(*k)
        {
            insert.1 = None;
        }
    }
    Skipped { objects, layers, patterns, symbols }
}

/// What changed between two versions of a document, as `document.patch`'s `keep` takes it: for a
/// caller whose copy of the document is `before`, to leave out of its patch what others changed
/// since.
pub fn changes_between(before: &Document, now: &Document) -> Value {
    let mut touched = Touched::default();
    touched.changes(before, now);
    let mut objects: Vec<u64> = touched.nodes.iter().map(|id| id.0).collect();
    let mut lists: Vec<Option<u64>> = touched.lists.iter().map(|id| id.map(|id| id.0)).collect();
    objects.sort_unstable();
    lists.sort_unstable();
    json!({ "objects": objects, "lists": lists, "patterns": touched.patterns, "symbols": touched.symbols })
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
    /// `keep`'s `{objects, lists, patterns, symbols}`.
    fn parse(keep: &Value) -> Result<Self> {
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

fn parse_node(json: Value, key: &str) -> Result<Node> {
    serde_json::from_value(json).map_err(|e| bad(CMD, format!("{key}: {e}")))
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

/// Layers hold the document's art: only a layer goes in the layer list, as the layer list does.
fn check_place(doc: &Document, parent: Option<NodeId>, node: &Node) -> Result<()> {
    let layer = matches!(node.kind, NodeKind::Layer { .. });
    match parent {
        None if !layer => Err(bad(CMD, "only layers go in the layer list (parent null)")),
        Some(p) if doc.node(p).is_none() => Err(bad(CMD, format!("no object {p}"))),
        _ => Ok(()),
    }
}

fn replace(doc: &mut Document, mut node: Node, keep: bool) -> Result<()> {
    let id = node.id;
    let parent = doc.parent_of(id);
    check_place(doc, parent, &node)?;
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
    let old = doc.node_mut(id).ok_or_else(|| bad(CMD, format!("replace: no object {id}")))?;
    if keep {
        let kept = old.children_mut().map(std::mem::take).unwrap_or_default();
        match node.children_mut() {
            Some(children) => *children = kept,
            None if kept.is_empty() => {}
            None => return Err(bad(CMD, format!("replace: object {id} has children and its new kind can't hold them"))),
        }
    }
    *old = node;
    Ok(())
}

/// Moves the objects in `slots` that are elsewhere into `parent`.
fn gather(doc: &mut Document, parent: Option<NodeId>, slots: &[NodeId]) -> Result<()> {
    let here: HashSet<NodeId> = doc.children(parent).ok_or_else(|| bad(CMD, "order: the parent holds no objects"))?.iter().map(|c| c.id).collect();
    for id in slots {
        if !here.contains(id) {
            let node = doc.node(*id).ok_or_else(|| bad(CMD, format!("order: no object {id}")))?;
            check_place(doc, parent, node)?;
            doc.move_node(*id, parent, usize::MAX).map_err(|e| bad(CMD, format!("order: {e}")))?;
        }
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
