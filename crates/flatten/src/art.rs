//! Small helpers that the flattening shares with the engine's commands.

use std::borrow::Cow;
use std::sync::Arc;

use vectorcraft_doc::depth::DepthLimit;
pub use vectorcraft_doc::is_trace_group;
use vectorcraft_doc::{Document, Knockout, Node, NodeId};

// ---------- Rasterize / Crop ----------

pub const MAX_PIXELS: f64 = 64.0e6;

/// A copy of `doc` whose only content is `nodes` (paint order), for offscreen rendering. Objects that
/// `doc` draws apart from a knockout page ([`vectorcraft_doc::Document::in_knockout_page`]) do not knock
/// each other out in the copy.
pub fn isolated_doc(doc: &Document, nodes: Vec<Node>) -> Document {
    let mut tmp = doc.clone();
    if !nodes.is_empty() {
        tmp.page_knockout = nodes.iter().any(|n| doc.in_knockout_page(n.id));
    }
    let mut layer = Node::layer(NodeId(u64::MAX), "raster", vectorcraft_doc::LayerColor::Preset(0));
    if let Some(ch) = layer.children_mut() {
        *ch = nodes.into_iter().map(Arc::new).collect();
    }
    tmp.layers = vec![Arc::new(layer)];
    tmp
}

/// [`isolated_doc`] of `nodes`, copies of objects of `doc`, which knock each other out as the layers and
/// groups around them in `doc` say. Objects that only some of those hold are in groups for them, which
/// have their Knockout Group and nothing else of them.
pub fn isolated_objects(doc: &Document, nodes: Vec<Node>) -> Document {
    let (knockout, around) = shared_knockout(doc, &nodes);
    let nodes = in_knockout_groups(around.into_iter().zip(nodes).collect(), 0);
    let mut tmp = isolated_doc(doc, nodes);
    tmp.page_knockout = knockout;
    tmp
}

/// `doc` and `nodes`, copies of objects of `doc`, to draw the objects without the layers and groups around
/// them as [`isolated_objects`] does: with the Page Knockout Group that stands for what is around all of
/// them, and those that only some layers and groups hold in groups for these.
pub fn with_knockout_around(doc: &Document, nodes: Vec<Node>) -> (Cow<'_, Document>, Vec<Node>) {
    let (knockout, around) = shared_knockout(doc, &nodes);
    let nodes = in_knockout_groups(around.into_iter().zip(nodes).collect(), 0);
    if knockout == doc.page_knockout {
        return (Cow::Borrowed(doc), nodes);
    }
    let mut doc = doc.clone();
    doc.page_knockout = knockout;
    (Cow::Owned(doc), nodes)
}

/// Whether what is around all of `nodes`, objects of `doc`, makes them knock each other out, and for each
/// of them the [`knockout_changes`] in what is around only some.
fn shared_knockout(doc: &Document, nodes: &[Node]) -> (bool, Vec<Vec<KnockoutAround>>) {
    let mut around: Vec<_> = nodes.iter().map(|n| knockout_changes(doc, n.id)).collect();
    let Some(first) = around.first().cloned() else { return (doc.page_knockout, around) };
    let shared = around.iter().fold(first.len(), |most, other| first.iter().zip(other).take(most).take_while(|(a, b)| a == b).count());
    let knockout = shared.checked_sub(1).and_then(|last| first.get(last)).map_or(doc.page_knockout, |around| around.knocks_out);
    for changes in &mut around {
        changes.drain(..shared);
    }
    (knockout, around)
}

/// A layer or group whose knockout matters to the objects in it ([`knockout_changes`]).
#[derive(Clone, Copy, PartialEq)]
struct KnockoutAround {
    id: NodeId,
    /// Whether its members knock each other out.
    knocks_out: bool,
    /// Its [`Node::knockout_shape`] when it is one element of a knockout group around it. It removes there what
    /// all of it covers.
    element_shape: Option<bool>,
}

/// The layers and groups around object `id` of `doc`, outermost first, whose members knock each other out
/// where the art around them does not, or the other way around, and those that are elements of a knockout
/// group.
fn knockout_changes(doc: &Document, id: NodeId) -> Vec<KnockoutAround> {
    let mut changes = vec![];
    // A layer that is drawn apart from a knockout page counts as a change from it.
    let (mut around, mut enclosing) = (doc.page_knockout, doc.in_knockout_page(id));
    for holder in doc.ancestry(id).unwrap_or_default().into_iter().filter(|holder| *holder != id) {
        let Some(n) = doc.node(holder) else { continue };
        let element_shape = (enclosing && !n.passes_knockout_through()).then_some(n.knockout_shape);
        enclosing = n.members_knock_out(enclosing);
        if enclosing != around || element_shape.is_some() {
            changes.push(KnockoutAround { id: holder, knocks_out: enclosing, element_shape });
            around = enclosing;
        }
    }
    changes
}

/// `items` in paint order, each with the [`knockout_changes`] around it, with successive objects of the same
/// layer or group in one group that has its knockout, from the `depth`th change on. A single object that a
/// knockout group makes no difference to stays out of one.
fn in_knockout_groups(items: Vec<(Vec<KnockoutAround>, Node)>, depth: usize) -> Vec<Node> {
    let mut out = vec![];
    let mut items = items.into_iter().peekable();
    while let Some((around, n)) = items.next() {
        let Some(KnockoutAround { id, knocks_out, element_shape }) = around.get(depth).copied() else {
            out.push(n);
            continue;
        };
        let mut run = vec![(around, n)];
        while let Some(next) = items.next_if(|(around, _)| around.get(depth).is_some_and(|other| other.id == id)) {
            run.push(next);
        }
        let mut members = in_knockout_groups(run, depth + 1);
        // One object has nothing beside it to knock out, unless its own members take the setting. An element of
        // a knockout group removes as much as all of it covers there, and one object of it can remove more.
        let alone = |n: &mut Node| knocks_out && element_shape.is_none() && n.members_knock_out(true) == n.members_knock_out(false);
        if members.len() == 1
            && let Some(n) = members.pop_if(alone)
        {
            out.push(n);
            continue;
        }
        let mut group = Node::group(id, members.into_iter().map(Arc::new).collect());
        group.knockout = if knocks_out { Knockout::On } else { Knockout::Off };
        group.knockout_shape = element_shape.unwrap_or_default();
        out.push(group);
    }
    out
}

pub fn unique_key(d: &Document, stem: &str) -> String {
    let mut i = d.images.len() + 1;
    loop {
        let k = format!("{stem}-{i}");
        if !d.images.contains_key(&k) {
            return k;
        }
        i += 1;
    }
}

/// The error of an edit that would nest objects deeper than [`vectorcraft_doc::MAX_DEPTH`].
pub const TOO_DEEP: &str = "objects can't be nested more than 32 deep";

/// The error of an edit that would make symbols or patterns draw objects deeper than
/// [`vectorcraft_doc::depth::MAX_DRAWN_DEPTH`].
pub const DRAWN_TOO_DEEP: &str = "symbols and patterns can't draw objects more than 128 deep";

/// The error of an edit that would pass `limit`: [`TOO_DEEP`] or [`DRAWN_TOO_DEEP`].
pub fn too_deep(limit: DepthLimit) -> &'static str {
    match limit {
        DepthLimit::Nested => TOO_DEEP,
        DepthLimit::Drawn => DRAWN_TOO_DEEP,
    }
}
