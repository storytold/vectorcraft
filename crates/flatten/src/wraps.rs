//! The text wrap options of art that takes the place of several objects.

use std::cell::Cell;
use std::sync::Arc;

use craft_geom::PathData;
use serde_json::{Value, json};
use vectorcraft_doc::text::{MAX_TAKEN_WRAP, clipping_wrap_members, wrap_members, wrap_outline_units};
use vectorcraft_doc::{Node, NodeKind, TextWrap};

use crate::Result;

/// The warning of a command whose art goes without the text wrap options of its sources because of
/// a limit on the work of wrapping type around it: the outline limit of [`Node::take_text_wrap`],
/// [`pieces_keep`] or the wrap budget of an edit.
pub const WRAPS_DROPPED: &str = "Text Wrap: wrapping text around the new art would take too much work, so text wrap options were removed from it";

thread_local! {
    /// Whether [`note_dropped`] was called with `true` in the running [`with_dropped`].
    static DROPPED: Cell<bool> = const { Cell::new(false) };
    /// Whether a [`with_dropped`] is running.
    static REPORTING: Cell<bool> = const { Cell::new(false) };
}

/// Sets [`REPORTING`] until it is dropped, also when the run panics.
struct Reporting(bool);

impl Reporting {
    fn start() -> Self {
        Self(REPORTING.replace(true))
    }
}

impl Drop for Reporting {
    fn drop(&mut self) {
        REPORTING.set(self.0);
    }
}

/// What [`with_dropped`] keeps on a thread, carried to another thread that does part of the work of its `run`
/// ([`vectorcraft_doc::depth::with_deep_stack`]): the losses noted so far, and whether they are reported.
#[derive(Clone, Copy)]
pub struct Carried {
    dropped: bool,
    reporting: bool,
}

/// The state of this thread.
pub fn carried() -> Carried {
    Carried { dropped: DROPPED.get(), reporting: REPORTING.get() }
}

impl Carried {
    /// Puts this state on the calling thread.
    pub fn set(self) {
        DROPPED.set(self.dropped);
        REPORTING.set(self.reporting);
    }
}

/// Whether the running command reports losses of text wrap options ([`with_dropped`]), so its edit
/// can take options off art that is too much work to wrap type around.
pub fn reports_losses() -> bool {
    REPORTING.get()
}

/// Note for [`with_dropped`] that art put in the document goes without its source's text wrap
/// options when `dropped`, what [`Node::take_text_wrap`] returned for it.
pub fn note_dropped(dropped: bool) {
    DROPPED.set(DROPPED.get() || dropped);
}

/// What `run` returns, and whether it noted a loss of text wrap options ([`note_dropped`]). A loss
/// also counts for a `with_dropped` around this one. When `run` fails, its edit is undone and its
/// losses do not count.
pub fn with_dropped<T>(run: impl FnOnce() -> Result<T>) -> Result<(T, bool)> {
    let _reporting = Reporting::start();
    let outer = DROPPED.replace(false);
    let out = run();
    let dropped = DROPPED.replace(outer);
    let out = out?;
    note_dropped(dropped);
    Ok((out, dropped))
}

/// What `run` returns. `run` changes a copy of the document, so the losses it notes
/// ([`note_dropped`]) do not count.
pub fn on_copy<T>(run: impl FnOnce() -> T) -> T {
    let outer = DROPPED.get();
    let out = run();
    DROPPED.set(outer);
    out
}

/// Append a warning to the joined text and the list of individual warnings.
pub fn append_warning(reply: &mut Value, warning: &str) {
    reply["warning"] = match reply["warning"].as_str() {
        Some(before) if !before.is_empty() => json!(format!("{before}; {warning}")),
        _ => json!(warning),
    };
    if let Some(details) = reply["warningDetails"].as_array_mut() {
        details.push(json!(warning));
    } else {
        reply["warningDetails"] = json!([warning]);
    }
}

/// Append [`WRAPS_DROPPED`] to both warning fields when `dropped` and it is absent from `warningDetails`.
pub fn warn_dropped(reply: &mut Value, dropped: bool) {
    if dropped && !reply["warningDetails"].as_array().is_some_and(|details| details.iter().any(|detail| detail == WRAPS_DROPPED)) {
        append_warning(reply, WRAPS_DROPPED);
    }
}

/// Whether type looks for wrap objects inside `n`: only groups and layers hold any.
pub fn holds_objects(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
}

/// The options type runs around `n` itself with. A layer has none.
fn own_wrap(n: &Node) -> Option<TextWrap> {
    n.extras().wrap.filter(|_| !n.is_layer())
}

/// Whether `n` is a wrap object that type runs around.
pub fn is_wrap_object(n: &Node) -> bool {
    own_wrap(n).is_some()
}

/// Calls `f` with the visible wrap objects in `n` that type runs around: `n` itself, or the
/// outermost ones in its groups and layers.
fn each_wrap_object<'a>(n: &'a Node, f: &mut impl FnMut(&'a Node)) {
    if !n.visible {
        return;
    }
    if is_wrap_object(n) {
        f(n);
    } else if holds_objects(n) {
        n.children().into_iter().flatten().for_each(|c| each_wrap_object(c, f));
    }
}

/// Whether type runs around `n` or something in it.
pub fn shows_wrap_object(n: &Node) -> bool {
    n.visible && (is_wrap_object(n) || (holds_objects(n) && n.children().into_iter().flatten().any(|c| shows_wrap_object(c))))
}

/// The options that every wrap object in `art` has. `None` when they differ or there is no wrap
/// object.
pub fn shared_by_wrap_objects<'a>(art: impl IntoIterator<Item = &'a Node>) -> Option<TextWrap> {
    let (mut first, mut same) = (None, true);
    for n in art {
        each_wrap_object(n, &mut |w| same &= *first.get_or_insert(w.extras().wrap) == w.extras().wrap);
    }
    first.flatten().filter(|_| same)
}

/// Whether type runs around all of the region that clipping path `n` clips to: around `n` itself,
/// around each of its members that clip, or around one of them when `n` clips to where they overlap,
/// which lies in each. The same goes for a group among the members ([`Node::holds_clip_overlap`]).
pub fn wraps_clip_region(n: &Node) -> bool {
    if !n.visible || is_wrap_object(n) || !holds_objects(n) {
        return n.visible && is_wrap_object(n);
    }
    let children = n.children().map(Vec::as_slice).unwrap_or_default();
    if n.clips() {
        return n.clipping_path().is_some_and(|c| wraps_clip_region(c));
    }
    let mut wraps = children.iter().filter(|c| c.visible && c.has_clip_shapes()).map(|c| wraps_clip_region(c));
    if n.clips_by_overlap() { wraps.any(|w| w) } else { wraps.reduce(|all, w| all && w).unwrap_or(false) }
}

/// How much the outlines that type takes from the wrap objects in `art` hold, in anchors and
/// subpaths.
pub fn wrapped_units<'a>(art: impl IntoIterator<Item = &'a Node>) -> usize {
    let mut units = 0usize;
    for n in art {
        each_wrap_object(n, &mut |w| units = units.saturating_add(wrap_outline_units(w)));
    }
    units
}

/// The most anchors and subpaths that the pieces of a group have for type to run around their joined
/// area. Past it, layout takes the box of the group without a negative offset, or one piece of it
/// with Invert Wrap. The groups that type in one frame runs around share the work of joining, so
/// layout can do the same for a smaller group next to others.
const MAX_JOINED_UNITS: usize = 800;

/// Whether a group of `pieces` keeps the options `wrap` of sources whose outlines hold
/// `source_units` anchors and subpaths. Pieces with more than the sources and [`MAX_TAKEN_WRAP`] do
/// not, nor do pieces that type would not run into, or inside, as it does with the sources.
pub fn pieces_keep(wrap: TextWrap, pieces: &[Arc<Node>], source_units: usize) -> bool {
    let units = pieces.iter().fold(0usize, |sum, n| sum.saturating_add(wrap_outline_units(n)));
    let joins = || units <= MAX_JOINED_UNITS || pieces.iter().map(|n| wrap_members(n).len()).sum::<usize>() < 2;
    units <= source_units.max(MAX_TAKEN_WRAP) && (!runs_inside(wrap) || joins())
}

/// Whether the pieces of `n` are few enough for type to run into, or inside, their joined area. A clipping
/// path that clips to where members overlap wraps type by that area ([`clip_pieces_join`]).
pub fn pieces_join(n: &Node) -> bool {
    wrap_outline_units(n) <= MAX_JOINED_UNITS || (n.is_clipping_path() && clip_pieces_join(n)) || wrap_members(n).len() < 2
}

/// Whether `n` wraps type by one piece, or by few enough to join, where it is a clipping path, because it or
/// a group in it clips to where its members overlap.
pub fn clip_pieces_join(n: &Node) -> bool {
    if !n.holds_clip_overlap() {
        return false;
    }
    let pieces = clipping_wrap_members(&Arc::new(n.clone()));
    let units = |piece: &PathData| piece.subpaths.iter().fold(piece.subpaths.len(), |sum, s| sum + s.anchors.len());
    pieces.len() < 2 || pieces.iter().map(units).sum::<usize>() <= MAX_JOINED_UNITS
}

/// Whether type runs into, or inside, the joined area of `source` as its options ask, and cannot do so
/// with `art`, which has the same options and too many pieces to join ([`pieces_join`]).
pub fn stops_joining(source: &Node, art: &Node) -> bool {
    art.extras().wrap.is_some_and(runs_inside) && !pieces_join(art) && pieces_join(source)
}

/// Whether type runs into the objects that have these options, or inside them.
pub fn runs_inside(wrap: TextWrap) -> bool {
    wrap.invert || wrap.offset < 0.0
}

/// [`Node::take_text_wrap`] of `from` for `art`, which also goes without the options when its pieces are
/// too many to join for them ([`stops_joining`]). Returns whether a limit drops the options.
#[must_use = "a command warns when a limit drops the options"]
pub fn take_joinable_wrap(art: &mut Node, from: &Node) -> bool {
    let too_large = art.take_text_wrap(from);
    let unjoined = from.extras().wrap.is_some() && stops_joining(from, art);
    if unjoined {
        art.extras_mut().wrap = None;
    }
    too_large || unjoined
}

pub fn holds_wrap(n: &Node) -> bool {
    n.extras().wrap.is_some() || n.children().into_iter().flatten().any(|c| holds_wrap(c))
}

/// Gives `n` the options `wrap`, or none, and takes those of everything in it.
pub fn set_wrap_alone(n: &mut Node, wrap: Option<TextWrap>) {
    if holds_wrap(n) {
        clear_wraps(n);
    }
    if wrap.is_some() {
        n.extras_mut().wrap = wrap;
    }
}

/// Takes the options type runs around `n` and everything in it with.
pub(crate) fn clear_wraps(n: &mut Node) {
    if n.extras().wrap.is_some() {
        n.extras_mut().wrap = None;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| holds_wrap(c)) {
        clear_wraps(Arc::make_mut(c));
    }
}

/// Gives `plain`, the art that `source` is drawn as, the options type runs around `source` with.
/// Nothing in it has any: type does not run around the objects in the symbol of an instance.
pub fn carry_wrap(source: &Node, plain: &mut Node) {
    set_wrap_alone(plain, own_wrap(source));
}

#[cfg(test)]
mod tests {
    use craft_geom::kurbo;
    use vectorcraft_doc::{Appearance, NodeId};

    use super::*;

    /// A disk with 500 anchors: two of them have more than [`MAX_JOINED_UNITS`].
    fn disk(id: u64, x: f64) -> Arc<Node> {
        let mut path = kurbo::BezPath::new();
        for i in 0..500 {
            let (sin, cos) = (f64::from(i) * std::f64::consts::TAU / 500.0).sin_cos();
            let p = kurbo::Point::new(x + 50.0 * cos, 50.0 * sin);
            if i == 0 { path.move_to(p) } else { path.line_to(p) }
        }
        path.close_path();
        Arc::new(Node::path(NodeId(id), craft_geom::PathData::from_bezpath(&path), Appearance::default()))
    }

    /// A clipping path wraps by one piece when all of it is one overlap, its own or that of the only group
    /// in it. A second member makes two pieces, which join when what they clip to has few enough anchors. A
    /// group that is no clipping path has all the anchors of its members.
    #[test]
    fn a_clipping_path_joins_where_all_of_it_is_one_overlap() {
        let mut overlap = Node::group(NodeId(1), vec![disk(2, 0.0), disk(3, 30.0)]);
        overlap.extras_mut().clip_intersect = true;
        let inner = Arc::new(overlap.clone());
        let small = craft_geom::shapes::rectangle(kurbo::Rect::new(200.0, 0.0, 210.0, 10.0));
        let small = Node::path(NodeId(6), small, Appearance::default());
        let cases = [
            ("its own overlap", overlap, true),
            ("a group in it", Node::group(NodeId(4), vec![Arc::clone(&inner)]), true),
            ("a group and a small path", Node::group(NodeId(4), vec![Arc::clone(&inner), Arc::new(small)]), true),
            ("a group and a path", Node::group(NodeId(4), vec![inner, disk(5, 200.0)]), false),
        ];
        for (case, mut n, joins) in cases {
            assert!(!pieces_join(&n), "{case}: no clipping path");
            n.set_clipping_path(true);
            assert_eq!(pieces_join(&n), joins, "{case}");
        }
    }
}
