//! The art of the placed documents that a live object shows, for expanding the object: its images,
//! symbols, patterns, swatches, brushes, graph designs and composite fonts join a copy of the
//! document as placing the files without Link brings them in ([`super::adopt`]), before the object
//! is evaluated.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;

use vectorcraft_doc::placed_document::{MAX_DEPTH, MAX_PLACED_READS, ReadDocument, full_bytes, read, read_saved_preview};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_engine_base::{Result, bad};
use vectorcraft_render::effects::{has_random, settle_random};

use super::adopt::{adopt_beside, each_mut, placed_documents};

/// A copy of `d` in which the placed documents that the objects in `n`, a live object of `d`, show
/// give art that names the copy's resources; `None` when they show no placed document. The files
/// in the opacity mask and effects of `n` itself, which stay live, are left out. The objects of
/// that art get new ids in place of those in `own`, the ids `n` holds, and its random effects are
/// fixed at the results they have on the canvas ([`settle_random`]). A file that can't be read shows
/// its preview, as on the canvas. An error when the preview of a file placed in the objects
/// themselves can't be read either, when resources can't join the document, when the files show each
/// other or go more than [`MAX_DEPTH`] files deep, or when more than [`MAX_PLACED_READS`] nested
/// files need to be read.
/// [`super::adopt::copy_added`] brings the resources that the expanded art uses into `d`.
pub fn with_placed_art(d: &Document, n: &Node, own: &HashSet<NodeId>, cmd: &str) -> Result<Option<Document>> {
    if !crate::plates::with_brush_art(d).has_placed() {
        return Ok(None);
    }
    let content: Vec<Node> = n.children().into_iter().flatten().map(|c| Node::clone(c)).collect();
    let mut waiting: VecDeque<_> = placed_documents(d, &content).into_iter().map(|p| (p, 0)).collect();
    if waiting.is_empty() {
        return Ok(None);
    }
    // The placed documents among the objects themselves are replaced by their art. Those in masks,
    // patterns, brushes and symbols can stay as they are.
    let mut direct = HashSet::new();
    for c in &content {
        c.walk(&mut |c| {
            if let NodeKind::PlacedDocument(p) = &c.kind {
                direct.insert(p.key.clone());
            }
        });
    }
    let mut doc = d.clone();
    let mut shown: BTreeMap<String, Shown> = BTreeMap::new();
    let mut nested = 0;
    // Files are read in the order of how deep they are, so a file that is placed at several depths
    // is read for the least of them.
    while let Some((p, depth)) = waiting.pop_front() {
        if depth >= MAX_DEPTH {
            return Err(bad(cmd, format!("{} is in placed documents more than {MAX_DEPTH} deep", p.link.name())));
        }
        if shown.contains_key(&p.key) {
            continue;
        }
        nested += usize::from(depth > 0);
        if nested > MAX_PLACED_READS {
            return Err(bad(cmd, format!("more than {MAX_PLACED_READS} nested placed documents")));
        }
        let file = doc.images.get(&p.key).and_then(|blob| {
            let full = full_bytes(&p, blob);
            full.and_then(|bytes| read(&p, &bytes)).or_else(|| read_saved_preview(&p, blob))
        });
        let mut entry = Shown { name: p.link.name().to_owned(), art: None, inner: vec![] };
        if let Some(file) = file {
            let mut art = [(*file.art).clone()];
            let mut source = previews_by_content(&file.doc, &mut art[0]);
            let tiles = file.doc.patterns.iter().flat_map(|p| &p.art);
            if file.doc.symbols.iter().map(|s| &s.art).chain(tiles).any(|art| has_random(art)) {
                settle_resources(source.get_or_insert_with(|| Document::clone(&file.doc)));
            }
            settle_random(&mut art[0]);
            let beside: Vec<&Node> = shown.values().filter_map(|entry| Some(&entry.art.as_ref()?.1)).collect();
            adopt_beside(&mut doc, source.as_ref().unwrap_or(&file.doc), &mut art, &beside, cmd)?;
            for q in placed_documents(&doc, &art) {
                entry.inner.push(q.key.clone());
                waiting.push_back((q, depth + 1));
            }
            let [mut art] = art;
            detach(&mut doc, &mut art, own);
            entry.art = Some((file, art));
        } else if direct.contains(&p.key) {
            return Err(bad(cmd, format!("{} and its preview can't be read", p.link.name())));
        }
        shown.insert(p.key.clone(), entry);
    }
    let mut below = BTreeMap::new();
    for key in shown.keys() {
        files_below(key, &shown, &mut vec![], &mut below, cmd)?;
    }
    // A file placed at another scale shows its symbols without their 9-slice guides.
    doc.add_unsliced_copies();
    let resources = Arc::new(doc.clone());
    for (key, entry) in shown {
        doc.give_placed_art(key, entry.art.as_ref().map(|(read, art)| (&**read, art.clone())), &resources);
    }
    Ok(Some(doc))
}

/// What the placed documents of one key show.
struct Shown {
    /// The file's name.
    name: String,
    /// The file and its art; `None` when neither the file nor a preview can be read.
    art: Option<(Arc<ReadDocument>, Node)>,
    /// The keys of the placed documents in the art.
    inner: Vec<String>,
}

/// How many files deep the art below `key` goes. `open` holds the keys of the files around it, and
/// `below` the depths found. An error when a file shows itself or the files go more than
/// [`MAX_DEPTH`] deep.
fn files_below<'a>(
    key: &'a str,
    shown: &'a BTreeMap<String, Shown>,
    open: &mut Vec<&'a str>,
    below: &mut BTreeMap<&'a str, usize>,
    cmd: &str,
) -> Result<usize> {
    let Some(entry) = shown.get(key) else { return Ok(0) };
    let too_deep = || bad(cmd, format!("{} is in placed documents more than {MAX_DEPTH} deep", entry.name));
    if open.len() >= MAX_DEPTH || open.contains(&key) {
        return Err(too_deep());
    }
    let depth = match below.get(key) {
        Some(depth) => *depth,
        None => {
            let mut deepest = 0;
            open.push(key);
            for inner in &entry.inner {
                deepest = deepest.max(1 + files_below(inner, shown, open, below, cmd)?);
            }
            open.pop();
            below.insert(key, deepest);
            deepest
        }
    };
    if open.len() + 1 + depth > MAX_DEPTH { Err(too_deep()) } else { Ok(depth) }
}

/// Give the objects of `art` whose ids are in `own` new ids of `d`, and drop the references of
/// connectors and dimensions to objects of the file, whose ids can name other objects in `d`.
fn detach(d: &mut Document, art: &mut Node, own: &HashSet<NodeId>) {
    vectorcraft_render::effects::fresh_ids_with(d, art, &mut own.clone(), Some(own), &mut |_, _| {});
    each_mut(art, &mut |n| {
        if let Some(e) = n.extras_if_any() {
            e.connector = None;
            if let Some(dimension) = &mut e.dimension {
                dimension.source = None;
            }
        }
    });
}

/// Fixes the random effects in the art of the symbols and pattern tiles of `d`, the document of a
/// placed file, at the results that the ids of the file give them ([`settle_random`]).
pub fn settle_resources(d: &mut Document) {
    let symbols = d.symbols.iter_mut().map(|s| &mut s.art);
    for art in symbols.chain(d.patterns.iter_mut().flat_map(|p| &mut p.art)).filter(|art| has_random(art)) {
        settle_random(Arc::make_mut(art));
    }
}

/// `d` with the previews that `art` shows stored under the keys of their content, as other images
/// are; `None` when it shows none.
fn previews_by_content(d: &Document, art: &mut Node) -> Option<Document> {
    let mut out = None;
    each_mut(art, &mut |n| {
        if let NodeKind::Image(im) = &mut n.kind
            && d.is_placed_preview(&im.key)
            && let Some(blob) = d.images.get(&im.key)
        {
            im.key = blob.content_key();
            out.get_or_insert_with(|| d.clone()).images.insert(im.key.clone(), blob.clone());
        }
    });
    out
}
