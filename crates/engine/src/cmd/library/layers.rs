//! The layers of art that goes into one layer or one piece of art: a library's graphic, a placed file, a
//! symbol or a pattern tile. Area type flows only around the wrap objects of its own top-level layer, so
//! art of several layers is put together without the text wrap options that would change its lines
//! there. A graphic of several layers that would flow another way on one layer is stored on several.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::text::{MAX_WRAP_WORK, wrap_sources, wrap_work};
use vectorcraft_doc::{Document, LayerColor, Node, NodeId, NodeKind, TextKind, TextObject, WrapShape};
use vectorcraft_text::{FontDb, layout};

use crate::cmd::textwrap::set_wrap;
use crate::cmd::textwrap_results::set_wrap_alone;

/// The warning of art whose type flows around a wrap object that was on another layer
/// ([`put_on_one_layer`]).
pub(in crate::cmd) const FLOWS_BETWEEN_LAYERS: &str = "Area type can flow around a wrap object that was on another layer, because the art of several layers is now on one layer. To change that, release the text wrap of that object.";

/// Area type that flows around a wrap object.
struct Flow {
    object: NodeId,
    text: NodeId,
    /// The outline of the object in the type's text space.
    shape: WrapShape,
    /// Whether the outline is near enough to the type's frame to change its lines ([`reaches`]).
    near: bool,
}

/// Whether the wrap object with outline `shape`, in the text space of area type `t`, is near enough
/// to change the lines of `t`. Invert Wrap keeps type out of all but the outline, wherever that is.
fn reaches(shape: &WrapShape, t: &TextObject) -> bool {
    let TextKind::Area { frame } = &t.kind else { return false };
    let offset = shape.wrap.offset.max(0.0);
    shape.wrap.invert || shape.path.bounds().zip(frame.bounds()).is_some_and(|(outline, frame)| outline.inflate(offset, offset).overlaps(frame))
}

/// Every pair of area type and a wrap object that it flows around in `doc`. `None` when working them
/// out takes more than [`MAX_WRAP_WORK`].
fn flows(doc: &Document) -> Option<Vec<Flow>> {
    if wrap_work(doc) > MAX_WRAP_WORK {
        return None;
    }
    let mut flows = vec![];
    wrap_sources(doc, |text, objects, shapes| {
        if let NodeKind::Text(t) = &text.kind {
            flows.extend(objects.iter().zip(shapes).map(|(n, shape)| Flow { object: n.id, text: text.id, near: reaches(&shape, t), shape }));
        }
    });
    Some(flows)
}

/// The candidate wrap objects that change the lines of nearby type. In threaded text they can also
/// move words to another frame, so they always count there.
fn changing(doc: &Document, flows: &[Flow], candidate: impl Fn(&Flow) -> bool) -> HashSet<NodeId> {
    // The most objects near one frame that are each laid out alone. Of more, all of them count.
    const MAX_INDIVIDUAL_LAYOUTS: usize = 8;
    let threaded: HashSet<NodeId> = doc.text_threads.iter().flatten().copied().collect();
    let mut changed = HashSet::new();
    // Wrap sources arrive in stacking order in one group per frame.
    for flows in flows.chunk_by(|a, b| a.text == b.text) {
        let Some(first) = flows.first() else { continue };
        let candidates: Vec<_> = flows.iter().map(|f| (f, f.near && candidate(f))).collect();
        let objects: Vec<_> = candidates.iter().filter_map(|(f, selected)| selected.then_some(f.object)).collect();
        if objects.is_empty() {
            continue;
        }
        if threaded.contains(&first.text) {
            changed.extend(objects);
            continue;
        }
        let Some(NodeKind::Text(t)) = doc.node(first.text).map(|n| &n.kind) else { continue };
        let mut t = (**t).clone();
        let mut lines = |include: &dyn Fn(NodeId) -> bool| {
            t.wrap = candidates.iter().filter(|(f, selected)| !selected || include(f.object)).map(|(f, _)| f.shape.clone()).collect();
            let layout = layout(FontDb::global(), &t);
            layout.lines.iter().map(|l| (l.start, l.end, l.x0, l.x1, l.baseline, l.region)).collect::<Vec<_>>()
        };
        let without = lines(&|_| false);
        let with_all = lines(&|_| true);
        if without == with_all {
            continue;
        }
        if (2..=MAX_INDIVIDUAL_LAYOUTS).contains(&objects.len()) {
            let individual: HashSet<_> = objects.iter().copied().filter(|&id| lines(&|object| object == id) != without).collect();
            if individual.len() < objects.len()
                && lines(&|id| individual.contains(&id)) == with_all
                && lines(&|id| !individual.contains(&id)) == without
            {
                changed.extend(individual);
                continue;
            }
        }
        changed.extend(objects);
    }
    changed
}

/// Puts the objects of `doc`, which are all on one layer, on a layer for each of the layers they came
/// from, when type would flow around the wrap object of another layer on one. `from` is the top-level
/// layer of each object, bottom first. The stacking order stays, so objects that are not stacked
/// layer by layer stay on one layer.
pub(super) fn keep_layers_apart(doc: &mut Document, from: &[NodeId]) {
    let [layer] = doc.layers.as_slice() else { return };
    let layer = layer.clone();
    let Some(art) = layer.children().filter(|art| art.len() == from.len()) else { return };
    let mut runs: Vec<(NodeId, Vec<Arc<Node>>)> = vec![];
    for (n, from) in art.iter().zip(from) {
        match runs.last_mut() {
            Some((last, run)) if last == from => run.push(n.clone()),
            _ => runs.push((*from, vec![n.clone()])),
        }
    }
    let distinct: HashSet<NodeId> = runs.iter().map(|(from, _)| *from).collect();
    if runs.len() < 2 || distinct.len() < runs.len() {
        return;
    }
    let on_one = flows(doc);
    let mut layers = Vec::with_capacity(runs.len());
    for (i, (_, run)) in runs.into_iter().enumerate() {
        let mut own = (*layer).clone();
        if i > 0 {
            own.id = doc.alloc_id();
            own.name = own.name.map(|name| format!("{name} {}", i + 1));
        }
        if let Some(children) = own.children_mut() {
            *children = run;
        }
        layers.push(Arc::new(own));
    }
    let one = std::mem::replace(&mut doc.layers, layers);
    // Each flow on several layers is one on a single layer too, so as many are the same ones.
    if let (Some(on_one), Some(apart)) = (on_one, flows(doc))
        && on_one.len() == apart.len()
    {
        doc.layers = one;
    }
}

/// Puts the art of the layers of `doc`, the measured document of a graphic, on one layer. The objects
/// that would change the lines of another layer's area type there lose their text wrap options. An
/// object that also changes the lines of its own layer's type keeps them, and so does one that holds
/// area type, which would start to flow around the objects above. Returns whether there is such an
/// object: the type then has to be measured again. Objects in one that loses its options keep theirs
/// where they change no lines ([`release_inner`]).
pub(super) fn put_on_one_layer(doc: &mut Document) -> bool {
    let [first, _, ..] = doc.layers.as_slice() else { return false };
    let mut one = Node::layer(first.id, "", LayerColor::Preset(0));
    if let Some(children) = one.children_mut() {
        *children = doc.layers.iter().filter_map(|l| l.children()).flatten().cloned().collect();
    }
    let apart = flows(doc);
    doc.layers = vec![Arc::new(one)];
    let (Some(apart), Some(on_one)) = (apart, flows(doc)) else { return true };
    let own: HashSet<(NodeId, NodeId)> = apart.iter().map(|f| (f.object, f.text)).collect();
    let _fonts = (!doc.composite_fonts.is_empty()).then(|| FontDb::global().lend_document_composite_fonts(&doc.composite_fonts));
    let crossing = changing(doc, &on_one, |f| !own.contains(&(f.object, f.text)));
    let used = changing(doc, &apart, |f| crossing.contains(&f.object));
    let mut kept = false;
    let mut released = vec![];
    for id in crossing {
        if used.contains(&id) || doc.node(id).is_none_or(holds_area_type) {
            kept = true;
        } else if let Some(n) = doc.node_mut(id) {
            set_wrap(n, None);
            released.push(id);
        }
    }
    release_inner(doc, &released);
    kept
}

/// `objects` of `d`, bottom first, as they go together into one piece of art, such as that of a symbol:
/// without the text wrap options that [`put_on_one_layer`] takes. The second value is whether type can
/// flow around a wrap object of another layer there.
pub(in crate::cmd) fn join(d: &Document, objects: Vec<Node>) -> (Vec<Node>, bool) {
    join_from(d, objects, |objects| {
        let paths = d.index_paths(objects.iter().map(|n| n.id));
        paths.into_iter().filter_map(|(id, path)| Some((id, *path.first()?))).collect()
    })
}

/// [`join`] for `objects` that are `layers`, or objects directly in them, which are not in `d` anymore.
pub(in crate::cmd) fn join_layers(d: &Document, layers: &[Arc<Node>], objects: Vec<Node>) -> (Vec<Node>, bool) {
    if layers.len() < 2 {
        return (objects, false);
    }
    join_from(d, objects, |_| {
        let ids = |l: &Node| std::iter::once(l.id).chain(l.children().into_iter().flatten().map(|c| c.id)).collect::<Vec<_>>();
        layers.iter().enumerate().flat_map(|(i, l)| ids(l).into_iter().map(move |id| (id, i))).collect()
    })
}

/// [`join`] with the places of the layers that the objects are in, by the objects' ids, from `places_of`.
fn join_from(d: &Document, objects: Vec<Node>, places_of: impl FnOnce(&[Node]) -> HashMap<NodeId, usize>) -> (Vec<Node>, bool) {
    if objects.len() < 2 || !objects.iter().any(Node::holds_text_wrap) {
        return (objects, false);
    }
    let places = places_of(&objects);
    let mut doc = d.clone();
    doc.layers = vec![];
    let mut last = None;
    for n in objects {
        let from = places.get(&n.id).copied();
        if doc.layers.is_empty() || from != last {
            let layer = Node::layer(doc.alloc_id(), "", LayerColor::Preset(0));
            doc.layers.push(Arc::new(layer));
            last = from;
        }
        if let Some(children) = doc.layers.last_mut().and_then(|l| Arc::make_mut(l).children_mut()) {
            children.push(Arc::new(n));
        }
    }
    let flows_between_layers = put_on_one_layer(&mut doc);
    let mut joined = vec![];
    for layer in std::mem::take(&mut doc.layers) {
        if let Some(children) = Arc::unwrap_or_clone(layer).children_mut() {
            joined.extend(std::mem::take(children).into_iter().map(Arc::unwrap_or_clone));
        }
    }
    (joined, flows_between_layers)
}

/// Takes the text wrap options off the objects in the objects `released` that change the lines of type
/// in `doc`. Type flowed around none of them while the object they are in had options, and starts to
/// where that one has none.
fn release_inner(doc: &mut Document, released: &[NodeId]) {
    // An object that loses its options can hold more objects with some. When objects still change lines
    // after this many levels, all of them lose theirs.
    const MAX_ROUNDS: usize = 4;
    for round in 0..=MAX_ROUNDS {
        let mut inner = HashSet::new();
        for n in released.iter().filter_map(|id| doc.node(*id)) {
            n.walk(&mut |c| {
                if c.extras().wrap.is_some() {
                    inner.insert(c.id);
                }
            });
        }
        if inner.is_empty() {
            return;
        }
        let Some(flows) = flows(doc) else { break };
        let crossing = changing(doc, &flows, |f| inner.contains(&f.object));
        if crossing.is_empty() {
            return;
        }
        if round == MAX_ROUNDS {
            break;
        }
        for id in crossing {
            if let Some(n) = doc.node_mut(id) {
                set_wrap(n, None);
            }
        }
    }
    for id in released {
        if let Some(n) = doc.node_mut(*id) {
            set_wrap_alone(n, None);
        }
    }
}

/// Whether there is area type in `n`.
fn holds_area_type(n: &Node) -> bool {
    let mut found = false;
    n.walk(&mut |c| found |= matches!(&c.kind, NodeKind::Text(t) if matches!(t.kind, TextKind::Area { .. })));
    found
}
