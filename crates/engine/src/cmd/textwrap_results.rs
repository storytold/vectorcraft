//! The text wrap options of art that takes the place of several objects.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::text::wrap_outline_units;
use vectorcraft_doc::{Document, LayerColor, Node, NodeId, NodeKind, Selection, TextWrap};
pub(super) use vectorcraft_flatten::wraps::{
    WRAPS_DROPPED, append_warning, holds_objects, is_wrap_object, note_dropped, pieces_keep, set_wrap_alone, shared_by_wrap_objects,
    take_joinable_wrap, warn_dropped, with_dropped, wrapped_units, wraps_clip_region,
};
use vectorcraft_flatten::wraps::{clip_pieces_join, holds_wrap, on_copy, reports_losses, runs_inside, stops_joining};

use super::intertwine::{fit_expanded_wraps, fit_freed_wraps, fit_freed_wraps_within};
use super::repeater::{refresh_stored_wrap, same_stored_wrap_inputs, stored_wrap_stack};
use super::textwrap::WrapRefreshBudget;
use crate::{Result, Session};

/// [`Session::edit`] for an `f` that reports the text wrap options its own art loses. Also returns whether
/// other Global Edit members lost theirs ([`fit_spread_wraps`]).
pub(super) fn edit_reporting_peer_losses<T>(
    s: &mut Session,
    label: &str,
    f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
) -> Result<(T, bool)> {
    let edit = |d: &mut Document, sel: &mut Selection| on_copy(|| with_dropped(|| f(d, sel)));
    let ((out, own), peers) = with_dropped(|| s.edit(label, edit))?;
    note_dropped(own);
    Ok((out, peers))
}

/// After Global Edit gave the members `spread` the art that the edit from `before` to `d` made of another
/// member: each object that is now of another kind, or has a larger outline, takes its own text wrap options
/// again as that member does ([`take_joinable_wrap`]), and so do the groups around it
/// ([`drop_unjoined_wraps`]). Then the largest outlines among `selected`, `spread`, and the objects newly
/// exposed to type lose theirs as needed to fit the work limit ([`fit_freed_wraps`]). Only for a command
/// that reports such losses ([`reports_losses`]).
pub(super) fn fit_spread_wraps(before: &Document, d: &mut Document, selected: &[NodeId], spread: &[NodeId]) -> Result<()> {
    if !reports_losses() {
        return Ok(());
    }
    let mut remade = vec![];
    for n in spread.iter().filter_map(|id| d.node(*id)).filter(|n| holds_wrap(n)) {
        n.walk(&mut |c| {
            let replaced = |from: &Node| {
                if from.extras().wrap != c.extras().wrap {
                    return false;
                }
                if std::mem::discriminant(&from.kind) != std::mem::discriminant(&c.kind) {
                    return true;
                }
                from.kind != c.kind && wrap_outline_units(c) > wrap_outline_units(from)
            };
            if is_wrap_object(c) && before.node(c.id).is_some_and(replaced) {
                remade.push(c.id);
            }
        });
    }
    for id in remade {
        let Some(from) = before.node(id) else { continue };
        let Some(n) = d.node_mut(id).filter(|n| is_wrap_object(n)) else { continue };
        n.extras_mut().wrap = None;
        note_dropped(take_joinable_wrap(n, from));
    }
    let unjoined = drop_unjoined_wraps(before, d, spread);
    fit_freed_wraps(before, d, selected.iter().chain(spread).copied().chain(unjoined))
}

/// Fit the text wraps of the art `ids`, which the edit from `before` to `d` put in the place of other
/// objects, and of the groups around it. The ones whose pieces are now too many to join for their options
/// lose them ([`drop_unjoined_wraps`]). Then the largest outlines, including those newly exposed to type,
/// lose theirs as needed to fit the work limit ([`fit_freed_wraps`]). So do the groups around the art whose
/// outlines grew ([`grown_around`]).
pub(super) fn fit_made_wraps(before: &Document, d: &mut Document, ids: impl IntoIterator<Item = NodeId>) -> Result<()> {
    let ids: Vec<NodeId> = ids.into_iter().collect();
    let unjoined = drop_unjoined_wraps(before, d, &ids);
    let grown = grown_around(before, d, &ids);
    fit_freed_wraps(before, d, ids.into_iter().chain(unjoined).chain(grown))
}

/// The objects around the objects `ids` of `d` that have text wrap options and a larger outline than in
/// `before`. The own fills and strokes of a group that became paths add to its outline, also when that does
/// not count the object in `ids`, such as one in a blend.
fn grown_around(before: &Document, d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let mut seen = HashSet::new();
    let paths = d.index_paths(ids.iter().copied());
    let mut grown: Vec<NodeId> = ids.iter().filter_map(|id| d.ancestry_at(paths.get(id)?)).flatten().collect();
    grown.retain(|around| seen.insert(*around) && d.node(*around).is_some_and(is_wrap_object));
    // `before` lacks the objects that the edit made, and each one looked up on its own would search all of it.
    let from = before.index_paths(grown.iter().copied());
    grown.retain(|around| {
        let from = from.get(around).and_then(|path| before.node_at(path));
        d.node(*around).zip(from).is_some_and(|(n, from)| wrap_outline_units(n) > wrap_outline_units(from))
    });
    grown
}

/// Stored art `art`, the root of a symbol's, a pattern tile's, a brush's or an opacity mask's objects, which
/// an edit changed from `before`, with its area type wrapped around the wrap objects that it has now. The
/// art stays as it is when none of those objects changed. When that is more work than `budget` has left, the
/// objects `made` and the groups around them that count them or grew ([`grown_around`]) lose their text wrap
/// options, the largest outlines first, as needed to fit ([`fit_freed_wraps_within`]). When it does not fit
/// without them, all options stay and so do the shapes of the type ([`WrapRefreshBudget::keep_shapes`]).
pub(super) fn settle_stored_wraps(d: &Document, before: &Arc<Node>, art: Arc<Node>, made: &[NodeId], budget: &mut WrapRefreshBudget) -> Arc<Node> {
    if same_stored_wrap_inputs(before, &art) {
        return art;
    }
    if let Ok(settled) = refresh_stored_wrap(Arc::clone(&art), budget) {
        return settled;
    }
    let mut taken = HashSet::new();
    for root in [before, &art] {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
            taken.insert(n.id.0);
        });
    }
    let next_id = taken.iter().fold(d.peek_next_id(), |next, id| next.max(id.saturating_add(1)));
    let (old, mut fitted) = (on_a_layer(before, &taken, next_id), on_a_layer(&art, &taken, next_id));
    let grown = grown_around(&old, &fitted, made);
    let fits = with_dropped(|| {
        fit_freed_wraps_within(&old, &mut fitted, made.iter().copied().chain(grown), budget.left())?;
        budget.refresh_layers(&old, &mut fitted)
    });
    if fits.is_err() {
        budget.keep_shapes();
        return art;
    }
    let Some(stack) = fitted.layers.first().and_then(|layer| layer.children()).cloned() else { return art };
    if !matches!(art.kind, NodeKind::Group { clip: false, .. }) {
        return stack.into_iter().next().unwrap_or(art);
    }
    let mut root = Arc::unwrap_or_clone(art);
    if let Some(members) = root.children_mut() {
        *members = stack;
    }
    Arc::new(root)
}

/// A document whose one layer holds the objects of stored art `art` ([`stored_wrap_stack`]). The layer has the
/// highest id below `next_id`, or `next_id` itself, that is not among `taken`. The document gives out ids from
/// after `next_id`.
fn on_a_layer(art: &Arc<Node>, taken: &HashSet<u64>, next_id: u64) -> Document {
    let id = (0..=next_id).rev().find(|id| !taken.contains(id)).unwrap_or(next_id);
    let mut layer = Node::layer(NodeId(id), "", LayerColor::Preset(0));
    if let Some(objects) = layer.children_mut() {
        *objects = stored_wrap_stack(art).to_vec();
    }
    let mut alone = Document::new(1.0, 1.0);
    alone.raise_next_id(next_id.saturating_add(1));
    alone.layers = vec![Arc::new(layer)];
    alone
}

/// Take the text wrap options off the objects `ids` of `d`, those in them and the groups around them that
/// had the same options in `before` and could be joined for them there, and now have too many pieces
/// ([`stops_joining`]). Notes the loss ([`note_dropped`]) and returns the ids that lose their options.
pub(super) fn drop_unjoined_wraps(before: &Document, d: &mut Document, ids: &[NodeId]) -> Vec<NodeId> {
    drop_unjoined_wraps_unless(before, d, ids, |_, _| false)
}

/// [`drop_unjoined_wraps`] but for the objects that `keeps` picks.
pub(super) fn drop_unjoined_wraps_unless(
    before: &Document,
    d: &mut Document,
    ids: &[NodeId],
    mut keeps: impl FnMut(&Document, &Node) -> bool,
) -> Vec<NodeId> {
    let mut checked = HashSet::new();
    let mut unjoined = vec![];
    let mut check = |n: &Node| {
        if !is_wrap_object(n) || !n.extras().wrap.is_some_and(runs_inside) || !checked.insert(n.id) {
            return;
        }
        let stops = |from: &Node| !std::ptr::eq(from, n) && from.extras().wrap == n.extras().wrap && stops_joining(from, n);
        // Files keep no clipping mark on a group, and [`stops_joining`] goes by the mark.
        let clips_overlap = || d.parent_of(n.id).and_then(|p| d.node(p)).is_some_and(|p| p.clips_by(n)) && clip_pieces_join(n);
        if before.node(n.id).is_some_and(stops) && !clips_overlap() && !keeps(d, n) {
            unjoined.push(n.id);
        }
    };
    for id in ids {
        for around in d.ancestry(*id).unwrap_or_default() {
            if let Some(n) = d.node(around) {
                check(n);
            }
        }
        if let Some(n) = d.node(*id) {
            n.walk(&mut |c| check(c));
        }
    }
    unjoined.retain(|&id| {
        let Some(n) = d.node_mut(id) else { return false };
        n.extras_mut().wrap = None;
        note_dropped(true);
        true
    });
    unjoined
}

/// Puts `warning` in `reply`, and [`WRAPS_DROPPED`] after it when `dropped`. `warningDetails` lists them
/// when `dropped`.
pub(super) fn warn_then_dropped(reply: &mut Value, warning: Option<&str>, dropped: bool) {
    if let Some(warning) = warning {
        if dropped {
            append_warning(reply, warning);
        } else {
            reply["warning"] = json!(warning);
        }
    }
    warn_dropped(reply, dropped);
}

/// The options type runs around all the art of `objects` with. `None` when they differ or some of
/// the art has none.
pub(super) fn shared_by_all<'a>(objects: impl IntoIterator<Item = &'a Node, IntoIter: Clone>) -> Option<TextWrap> {
    let objects = objects.into_iter();
    if !objects.clone().all(wraps_whole) {
        return None;
    }
    shared_by_wrap_objects(objects)
}

/// Whether type runs around everything `n` shows: around the path a clip group clips by, or around
/// all of its art.
fn wraps_whole(n: &Node) -> bool {
    if is_wrap_object(n) {
        return true;
    }
    if !holds_objects(n) {
        return false;
    }
    let mut art = n.children_over_clipping_path().skip(usize::from(n.clips()));
    n.clipping_path().is_some_and(|c| wraps_clip_region(c)) || art.by_ref().filter(|c| c.visible && !c.holds_only_guides()).all(|c| wraps_whole(c))
}

/// Takes the options off the objects among `made`, and in them, that `d` has and `before`, the
/// document before the edit, does not, when wrapping the area type below them would exceed the work
/// limit of an edit, which would then be refused. The members `outlines` of such an object, paths
/// without paint that are there only for type to run around, go with the options. Says whether any
/// object lost its options, for the command to warn with [`WRAPS_DROPPED`].
pub(super) fn drop_costly_wraps(before: &Document, d: &mut Document, made: &[NodeId], outlines: &HashSet<NodeId>) -> bool {
    fn drop_new(before: &Document, n: &mut Node, outlines: &HashSet<NodeId>) -> bool {
        let mut dropped = false;
        if n.extras().wrap.is_some() && before.node(n.id).is_none() {
            n.extras_mut().wrap = None;
            dropped = true;
            if let Some(members) = n.children_mut().filter(|_| !outlines.is_empty()) {
                members.retain(|c| !outlines.contains(&c.id));
            }
        }
        for c in n.children_mut().into_iter().flatten().filter(|c| holds_wrap(c)) {
            dropped |= drop_new(before, Arc::make_mut(c), outlines);
        }
        dropped
    }

    if !made.iter().filter_map(|id| d.node(*id)).any(holds_wrap) || WrapRefreshBudget::fits(before, d) {
        return false;
    }
    let mut dropped = false;
    for id in made {
        if let Some(n) = d.node_mut(*id) {
            dropped |= drop_new(before, n, outlines);
        }
    }
    dropped
}

/// Takes text wrap options off flattened art, as far as the edit from `before` to `d` needs it to fit the
/// work limit. A Repeat that became its copies is a group with the id and the options it had, and such
/// groups lose theirs first. The objects `made` lose theirs only when the edit does not fit without those
/// of the groups. The paths `covered`, which are there only for type to run around, go when the group
/// around them has no options. Says whether an object among `made` lost its options.
pub(super) fn fit_flattened_wraps(before: &Document, d: &mut Document, made: &[NodeId], covered: &HashSet<NodeId>) -> crate::Result<bool> {
    let layers: Vec<NodeId> = before.layers.iter().map(|layer| layer.id).collect();
    fit_expanded_wraps(before, d, &layers)?;
    let dropped = drop_costly_wraps(before, d, made, covered);
    if dropped {
        fit_expanded_wraps(before, d, &layers)?;
    }
    if !covered.is_empty() {
        remove_unused_wrap_paths(d, covered);
    }
    Ok(dropped)
}

/// Removes the paths `covered` from the groups that have no text wrap options.
fn remove_unused_wrap_paths(d: &mut Document, covered: &HashSet<NodeId>) {
    let mut around = Vec::new();
    for layer in &d.layers {
        layer.walk(&mut |n| {
            if n.extras().wrap.is_none() && n.children().into_iter().flatten().any(|c| covered.contains(&c.id)) {
                around.push(n.id);
            }
        });
    }
    for id in around {
        if let Some(members) = d.node_mut(id).and_then(Node::children_mut) {
            members.retain(|c| !covered.contains(&c.id));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::{Value, json};
    use vectorcraft_doc::live::mesh_piece_nodes;
    use vectorcraft_doc::text::{MAX_TAKEN_WRAP, MAX_WRAP_WORK, changed_wrap_copy_units, wrap_outline_units};
    use vectorcraft_doc::{Document, Node, NodeKind, TextWrap};
    use vectorcraft_flatten::wraps::on_copy;

    use super::{
        WRAPS_DROPPED, drop_costly_wraps, drop_unjoined_wraps, fit_flattened_wraps, note_dropped, pieces_keep, shared_by_all, shared_by_wrap_objects,
        warn_dropped, with_dropped, wraps_whole,
    };
    use crate::cmd::textwrap::FitLimit;
    use crate::{NodeId, Session};

    const NEAR: TextWrap = TextWrap { offset: 6.0, invert: false };
    const FAR: TextWrap = TextWrap { offset: 20.0, invert: false };

    /// A document with area type 400 pt wide and high, and its id.
    fn page() -> (Session, u64) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let text = json!({"x": 0, "y": 0, "text": "word ".repeat(300), "size": 12, "area": {"width": 400, "height": 400}});
        let t = run(&mut s, "text.create", text)["id"].as_u64().unwrap();
        (s, t)
    }

    fn run(s: &mut Session, command: &str, params: Value) -> Value {
        s.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"))
    }

    /// A filled rectangle `[x, y, width, height]` with the options `wrap`, see-through or not.
    fn rectangle(s: &mut Session, [x, y, width, height]: [i32; 4], fill: &str, see_through: bool, wrap: Option<TextWrap>) -> u64 {
        let id = run(s, "shape.rectangle", json!({"x": x, "y": y, "width": width, "height": height}))["id"].as_u64().unwrap();
        run(s, "select.set", json!({"ids": [id]}));
        run(s, "paint.setFill", json!({"color": fill}));
        run(s, "paint.setStroke", json!({"none": true}));
        if see_through {
            run(s, "transparency.set", json!({"opacity": 50}));
        }
        if let Some(w) = wrap {
            run(s, "object.textWrap.make", json!({"ids": [id], "offset": w.offset, "invert": w.invert}));
        }
        id
    }

    /// Checks that `reply` warns once that the result lost its options when `dropped`, and has no
    /// warning otherwise.
    fn assert_warns(reply: &Value, dropped: bool, what: &str) {
        let expected = if dropped { (json!(WRAPS_DROPPED), json!([WRAPS_DROPPED])) } else { (Value::Null, Value::Null) };
        assert_eq!((reply["warning"].clone(), reply["warningDetails"].clone()), expected, "{what}");
    }

    fn node(s: &Session, id: u64) -> Node {
        s.doc().unwrap().doc.node(NodeId(id)).cloned().unwrap()
    }

    /// Where each line of type `t` can start and end, to a hundredth of a point.
    fn lines(s: &Session, t: u64) -> Vec<(f64, f64)> {
        let NodeKind::Text(text) = node(s, t).kind else { panic!("expected area type") };
        let round = |v: f64| (v * 100.0).round() / 100.0;
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text).lines.iter().map(|l| (round(l.avail.0), round(l.avail.1))).collect()
    }

    /// The options in `n` with the bounds of each object that has some, outermost first.
    fn wraps(n: &Node) -> Vec<(TextWrap, [i64; 4])> {
        let mut out = vec![];
        n.walk(&mut |c| {
            if let (Some(w), Some(b)) = (c.extras().wrap, c.geometric_bounds()) {
                out.push((w, [b.x0, b.y0, b.x1, b.y1].map(|v| v.round() as i64)));
            }
        });
        out
    }

    /// The places, to a point, that lines of type `t` start from beside a wrap object.
    fn starts(s: &Session, t: u64) -> Vec<i64> {
        let mut out: Vec<i64> = lines(s, t).iter().filter(|l| l.0 > 1.0).map(|l| l.0.round() as i64).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// An image 100 pt wide and high at the left edge of the type, one pixel to the point.
    fn image(s: &mut Session, wrap: Option<TextWrap>) -> u64 {
        let source = rectangle(s, [0, 100, 100, 100], "#336699", false, wrap);
        let id = run(s, "object.rasterize", json!({"ids": [source], "ppi": 72}))["id"].as_u64().unwrap();
        run(s, "select.set", json!({"ids": [id]}));
        id
    }

    /// Object Mosaic has the text wrap of its image, whether the image stays or not, and undo puts
    /// back the image and the lines of type.
    #[test]
    fn an_object_mosaic_keeps_the_text_wrap_of_its_image() {
        for (wrap, delete) in [(Some(NEAR), true), (Some(NEAR), false), (None, true)] {
            let (mut s, t) = page();
            let im = image(&mut s, wrap);
            let (before, original) = (lines(&s, t), node(&s, im));
            let mosaic = run(&mut s, "object.createObjectMosaic", json!({"columns": 2, "rows": 1, "deleteRaster": delete}));
            let id = mosaic["id"].as_u64().unwrap();
            assert_eq!(wraps(&node(&s, id)), wrap.map(|w| (w, [0, 100, 100, 200])).into_iter().collect::<Vec<_>>(), "{wrap:?} {delete}");
            assert_eq!(s.doc().unwrap().doc.node(NodeId(im)).is_none(), delete, "{wrap:?} {delete}");
            assert_eq!(starts(&s, t), if wrap.is_some() { vec![106] } else { vec![] }, "{wrap:?} {delete}");
            assert_eq!(lines(&s, t), before, "{wrap:?} {delete}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(node(&s, im), original, "{wrap:?} {delete}");
            assert_eq!(lines(&s, t), before, "{wrap:?} {delete}");
        }
    }

    /// A mosaic of 4,000 tiles has 20,000 anchors and subpaths and keeps the text wrap. With more
    /// tiles it is still made, without the options and with a warning.
    #[test]
    fn an_object_mosaic_past_the_outline_limit_has_no_text_wrap() {
        for (rows, wrap) in [(40, Some(NEAR)), (41, None)] {
            let (mut s, _) = page();
            image(&mut s, Some(NEAR));
            let mosaic = run(&mut s, "object.createObjectMosaic", json!({"columns": 100, "rows": rows, "deleteRaster": true}));
            assert_eq!(mosaic["tiles"], json!(100 * rows));
            assert_eq!(node(&s, mosaic["id"].as_u64().unwrap()).extras().wrap, wrap, "{rows} rows");
            assert_warns(&mosaic, wrap.is_none(), &format!("{rows} rows"));
        }
        // Sources with as large an outline raise the limit.
        let tile = std::sync::Arc::new(square(1, None));
        let tiles = vec![tile; MAX_TAKEN_WRAP / 5 + 1];
        assert!(!pieces_keep(NEAR, &tiles, 5));
        assert!(pieces_keep(NEAR, &tiles, MAX_TAKEN_WRAP + 5));
    }

    /// A Vector Halftone whose dots have more than 20,000 anchors and subpaths is made without the
    /// options, and the command warns.
    #[test]
    fn a_vector_halftone_past_the_outline_limit_has_no_text_wrap() {
        for (frequency, wrap) in [(24, Some(NEAR)), (60, None)] {
            let (mut s, _) = page();
            image(&mut s, Some(NEAR));
            let made = run(&mut s, "object.vectorHalftone", json!({"frequency": frequency}));
            assert_eq!(node(&s, made["id"].as_u64().unwrap()).extras().wrap, wrap, "{frequency} lines");
            assert_warns(&made, wrap.is_none(), &format!("{frequency} lines"));
        }
    }

    /// A mosaic keeps Invert Wrap when type can stay inside its tiles as it does inside the image:
    /// there are few enough of them to join, and no spacing between them. The command warns about
    /// too many tiles, and not about spacing.
    #[test]
    fn an_object_mosaic_keeps_invert_wrap_when_its_tiles_join() {
        let inside = TextWrap { offset: 0.0, invert: true };
        for (count, spacing, wrap) in [(4, 0, Some(inside)), (20, 0, None), (4, 3, None)] {
            let (mut s, t) = page();
            image(&mut s, Some(inside));
            let before = lines(&s, t);
            assert!(!before.is_empty() && before.iter().all(|l| l.1 < 101.0), "{before:?}");
            let params = json!({"columns": count, "rows": count, "spacingX": spacing, "spacingY": spacing, "deleteRaster": true});
            let mosaic = run(&mut s, "object.createObjectMosaic", params);
            assert_eq!(node(&s, mosaic["id"].as_u64().unwrap()).extras().wrap, wrap, "{count} {spacing}");
            assert_eq!(lines(&s, t) == before, wrap.is_some(), "{count} {spacing}");
            assert_warns(&mosaic, count == 20, &format!("{count} {spacing}"));
        }
        // A negative offset needs pieces that join too. One piece can be of any size.
        let tile = std::sync::Arc::new(square(1, None));
        for (wrap, count, kept) in [
            (TextWrap { offset: -2.0, invert: false }, 160, true),
            (TextWrap { offset: -2.0, invert: false }, 161, false),
            (inside, 161, false),
            (NEAR, 161, true),
        ] {
            assert_eq!(pieces_keep(wrap, &vec![tile.clone(); count], 5), kept, "{wrap:?} {count}");
        }
        let anchors = (0..900_i32).map(|i| f64::from(i) * std::f64::consts::TAU / 900.0);
        let points: Vec<craft_geom::Point> = anchors.map(|a| craft_geom::Point::new(a.cos() * 50.0, a.sin() * 50.0)).collect();
        let whole = Node::path(NodeId(1), craft_geom::PathData::new(vec![craft_geom::SubPath::polyline(&points, true)]), Default::default());
        assert!(pieces_keep(inside, &[std::sync::Arc::new(whole)], 5));
    }

    /// Vector Halftone has the options its objects share, once, on the group, whether they stay or
    /// not. With different options, or with an object without any, it has none.
    #[test]
    fn a_vector_halftone_keeps_the_text_wrap_its_objects_share() {
        let near = Some(NEAR);
        for (objects, expected) in [
            (vec![near], near),
            (vec![None], None),
            (vec![near, near], near),
            (vec![near, Some(FAR)], None),
            (vec![near, None], None),
            (vec![None, near], None),
        ] {
            for keep in [false, true] {
                let (mut s, t) = page();
                let ids: Vec<u64> = objects.iter().zip([100, 160]).map(|(w, y)| rectangle(&mut s, [0, y, 100, 60], "#336699", false, *w)).collect();
                run(&mut s, "select.set", json!({"ids": ids}));
                let (before, originals) = (lines(&s, t), ids.iter().map(|id| node(&s, *id)).collect::<Vec<_>>());
                let made = run(&mut s, "object.vectorHalftone", json!({"frequency": 18, "keepOriginal": keep}));
                let group = node(&s, made["id"].as_u64().unwrap());
                let found: Vec<TextWrap> = wraps(&group).into_iter().map(|(w, _)| w).collect();
                assert_eq!((group.extras().wrap, found), (expected, expected.into_iter().collect()), "{objects:?} {keep}");
                let beside = !starts(&s, t).is_empty();
                assert_eq!(beside, expected.is_some() || (keep && objects.iter().any(Option::is_some)), "{objects:?} {keep}");
                run(&mut s, "edit.undo", json!({}));
                assert_eq!(ids.iter().map(|id| node(&s, *id)).collect::<Vec<_>>(), originals, "{objects:?} {keep}");
                assert_eq!(lines(&s, t), before, "{objects:?} {keep}");
            }
        }
    }

    /// Vector Halftone of a group has the options of the wrap objects in it when they are all of its
    /// art. Its dots are too small for type to stay inside, so it does not keep Invert Wrap.
    #[test]
    fn a_vector_halftone_of_a_group_keeps_the_text_wrap_of_its_objects() {
        let inside = TextWrap { offset: 0.0, invert: true };
        for (upper, lower, expected) in [(NEAR, Some(NEAR), Some(NEAR)), (NEAR, None, None), (inside, Some(inside), None)] {
            let (mut s, _) = page();
            let ids = [(100, Some(upper)), (160, lower)].map(|(y, w)| rectangle(&mut s, [0, y, 100, 60], "#336699", false, w));
            run(&mut s, "select.set", json!({"ids": ids}));
            let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
            run(&mut s, "select.set", json!({"ids": [group]}));
            let made = run(&mut s, "object.vectorHalftone", json!({"frequency": 18}));
            let found: Vec<TextWrap> = wraps(&node(&s, made["id"].as_u64().unwrap())).into_iter().map(|(w, _)| w).collect();
            assert_eq!(found, expected.into_iter().collect::<Vec<_>>(), "{upper:?} {lower:?}");
            assert_warns(&made, false, "no limit takes the options");
        }
    }

    /// One object of a flatten case: its rectangle, fill, whether it is see-through, and its options.
    type Art = ([i32; 4], &'static str, bool, Option<TextWrap>);
    /// A flatten case: its name, its objects, the options in the result with the bounds of what has
    /// them, and where lines of type start beside them.
    type Flattened = (&'static str, Vec<Art>, Vec<(TextWrap, [i64; 4])>, Vec<i64>);

    /// Flatten Transparency keeps the options that every wrap object it flattens together has, on
    /// one object: the whole result, or a group of the regions the wrap objects cover. The regions of
    /// art without options stay out of that group. Undo puts back the objects and the lines of type.
    #[test]
    fn flattened_regions_keep_the_text_wrap_of_their_wrap_objects() {
        let (left, over) = ([0, 100, 100, 100], [50, 100, 100, 100]);
        let inside = TextWrap { offset: 0.0, invert: true };
        let cases: Vec<Flattened> = vec![
            ("one wrap object", vec![(left, "#336699", true, Some(NEAR))], vec![(NEAR, [0, 100, 100, 200])], vec![106]),
            ("no wrap object", vec![(left, "#336699", true, None)], vec![], vec![]),
            (
                "the same options",
                vec![(left, "#336699", false, Some(NEAR)), (over, "#cc3300", true, Some(NEAR))],
                vec![(NEAR, [0, 100, 150, 200])],
                vec![156],
            ),
            ("different options", vec![(left, "#336699", false, Some(NEAR)), (over, "#cc3300", true, Some(FAR))], vec![], vec![]),
            (
                "options on the lower one",
                vec![(left, "#336699", false, Some(NEAR)), (over, "#cc3300", true, None)],
                vec![(NEAR, [0, 100, 100, 200])],
                vec![106],
            ),
            (
                "options on the upper one",
                vec![(over, "#336699", false, None), (left, "#cc3300", true, Some(NEAR))],
                vec![(NEAR, [0, 100, 100, 200])],
                vec![106],
            ),
        ];
        assert_eq!(cases.len(), 6);
        for (name, art, expected, beside) in cases {
            let (mut s, t) = page();
            let ids: Vec<u64> = art.iter().map(|&(at, fill, see_through, wrap)| rectangle(&mut s, at, fill, see_through, wrap)).collect();
            let (before, originals) = (lines(&s, t), ids.iter().map(|id| node(&s, *id)).collect::<Vec<_>>());
            let made = run(&mut s, "object.flattenTransparency", json!({"ids": ids}));
            let group = node(&s, made["ids"][0].as_u64().unwrap());
            assert_eq!(wraps(&group), expected, "{name}");
            assert_eq!(starts(&s, t), beside, "{name}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(ids.iter().map(|id| node(&s, *id)).collect::<Vec<_>>(), originals, "{name}");
            assert_eq!(lines(&s, t), before, "{name}");
        }
        // Invert Wrap keeps the type inside the flattened object.
        let (mut s, t) = page();
        let id = rectangle(&mut s, [0, 0, 300, 300], "#336699", true, Some(inside));
        let before = lines(&s, t);
        assert!(before.len() > 5 && before.iter().all(|l| l.1 < 301.0), "{before:?}");
        run(&mut s, "object.flattenTransparency", json!({"ids": [id]}));
        assert_eq!(lines(&s, t), before);
    }

    /// The image of a flattened wrap object has its options, also beside a region of other art, and
    /// the options in a flattened group stay with the part that has them.
    #[test]
    fn flattened_images_and_groups_keep_the_text_wrap() {
        // The whole of the art as one image.
        let (mut s, t) = page();
        let id = rectangle(&mut s, [0, 100, 100, 100], "#336699", true, Some(NEAR));
        assert_eq!(starts(&s, t), [106]);
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [id], "balance": 0}));
        assert_eq!(made["rasterized"], json!(1));
        let group = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!((wraps(&group).len(), group.extras().wrap), (1, Some(NEAR)));
        // The image is a little larger than the art.
        let beside = starts(&s, t);
        assert!(beside.len() == 1 && (106..=109).contains(&beside[0]), "{beside:?}");

        // The image of a feathered wrap object, beside a region of the object under it.
        let (mut s, t) = page();
        let plain = rectangle(&mut s, [50, 100, 100, 100], "#cc3300", false, None);
        let wrapped = rectangle(&mut s, [0, 100, 100, 100], "#336699", true, Some(NEAR));
        run(&mut s, "effect.apply", json!({"effect": "stylize.feather", "params": {"radius": 2}}));
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [plain, wrapped], "clipComplexRegions": true}));
        assert_eq!(made["rasterized"], json!(1));
        let group = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!((wraps(&group).len(), group.extras().wrap), (1, None));
        let beside = starts(&s, t);
        assert!(!beside.is_empty() && beside.iter().all(|x| (100..=110).contains(x)), "{beside:?}");

        // A group of a wrap object and another object.
        let (mut s, t) = page();
        let wrapped = rectangle(&mut s, [0, 100, 100, 100], "#336699", true, Some(NEAR));
        let other = rectangle(&mut s, [50, 100, 100, 100], "#cc3300", true, None);
        run(&mut s, "select.set", json!({"ids": [wrapped, other]}));
        let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [group]}));
        let group = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!(wraps(&group), [(NEAR, [0, 100, 100, 200])]);
        assert_eq!(starts(&s, t), [106]);

        // A group of a wrap object and two opaque objects apart from it, which overlap and stay whole.
        let (mut s, t) = page();
        let wrapped = rectangle(&mut s, [0, 100, 100, 100], "#336699", true, Some(NEAR));
        let lower = rectangle(&mut s, [0, 250, 60, 30], "#cc3300", false, None);
        let upper = rectangle(&mut s, [30, 260, 60, 30], "#33cc00", false, None);
        run(&mut s, "select.set", json!({"ids": [wrapped, lower, upper]}));
        let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [group]}));
        assert_eq!((&made["vector"], &made["rasterized"]), (&json!(3), &json!(0)));
        let group = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!(wraps(&group), [(NEAR, [0, 100, 100, 200])]);
        assert_eq!(starts(&s, t), [106]);

        // A wrap object in a group with an effect, which becomes one image.
        let (mut s, t) = page();
        let wrapped = rectangle(&mut s, [0, 100, 100, 100], "#336699", false, Some(NEAR));
        let other = rectangle(&mut s, [50, 100, 50, 100], "#cc3300", false, None);
        run(&mut s, "select.set", json!({"ids": [wrapped, other]}));
        let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "select.set", json!({"ids": [group]}));
        run(&mut s, "effect.apply", json!({"effect": "stylize.feather", "params": {"radius": 2}}));
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [group]}));
        assert_eq!(made["rasterized"], json!(1));
        let group = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!((wraps(&group).len(), group.extras().wrap), (1, Some(NEAR)));
        assert!(!starts(&s, t).is_empty());
    }

    /// A rectangle of 5 anchors and subpaths with the options `wrap`.
    fn square(id: u64, wrap: Option<TextWrap>) -> Node {
        let mut n = Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
        n.extras_mut().wrap = wrap;
        n
    }

    fn group(wrap: Option<TextWrap>, children: Vec<Node>) -> Node {
        let mut n = Node::group(NodeId(9), children.into_iter().map(std::sync::Arc::new).collect());
        n.extras_mut().wrap = wrap;
        n
    }

    /// In a flattened group, the options stay with the object that has them when its stroke is
    /// outlined, and type runs around the stroke too.
    #[test]
    fn a_stroked_wrap_object_in_a_flattened_group_keeps_its_text_wrap() {
        let (mut s, t) = page();
        let wrapped = rectangle(&mut s, [0, 100, 100, 100], "#336699", true, Some(NEAR));
        run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
        run(&mut s, "stroke.set", json!({"weight": 4}));
        let other = rectangle(&mut s, [200, 100, 50, 100], "#cc3300", true, None);
        run(&mut s, "select.set", json!({"ids": [wrapped, other]}));
        let id = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
        assert_eq!(starts(&s, t), [106]);
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [id]}));
        let flat = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!(wraps(&flat), [(NEAR, [-2, 98, 102, 202])]);
        assert_eq!(starts(&s, t), [108]);
    }

    /// Hidden wrap objects and those inside one that has options itself do not count.
    #[test]
    fn shared_options_are_those_of_the_outermost_visible_wrap_objects() {
        let art = square;
        let mut hidden = art(3, Some(FAR));
        hidden.visible = false;
        let mixed = [art(1, Some(NEAR)), art(2, None), hidden];
        assert_eq!((shared_by_wrap_objects(&mixed), shared_by_all(&mixed)), (Some(NEAR), None));
        let nested = [group(Some(NEAR), vec![art(1, Some(FAR))]), art(2, Some(NEAR))];
        assert_eq!((shared_by_wrap_objects(&nested), shared_by_all(&nested)), (Some(NEAR), Some(NEAR)));
        let differing = [group(None, vec![art(1, Some(FAR))]), art(2, Some(NEAR))];
        assert_eq!((shared_by_wrap_objects(&differing), shared_by_all(&differing)), (None, None));
        assert!(wraps_whole(&differing[0]));
        let mut partly = group(None, vec![art(1, Some(NEAR)), art(2, None)]);
        assert!(!wraps_whole(&partly));
        // Type runs around a clipping path as around what it clips.
        partly.set_clips(true);
        assert!(wraps_whole(&partly));
        // A clipping path of several shapes needs options on each of them, or on one when it clips to
        // where they overlap. Hidden ones do not clip.
        let mut hidden = art(4, None);
        hidden.visible = false;
        for (members, overlap, whole) in [
            (vec![art(1, Some(NEAR)), art(2, None)], false, false),
            (vec![art(1, Some(NEAR)), art(2, None)], true, true),
            (vec![art(1, Some(NEAR)), art(2, Some(NEAR)), hidden], false, true),
        ] {
            let mut clip = group(None, members);
            clip.extras_mut().clip_intersect = overlap;
            let mut clipped = group(None, vec![clip, art(3, None)]);
            clipped.set_clips(true);
            assert_eq!(shared_by_all([&clipped]), whole.then_some(NEAR), "{overlap}");
        }
        // The options can be on the group of the shapes, or on all of the art they clip.
        for (clip, inside, shared) in [(Some(NEAR), None, Some(NEAR)), (None, Some(NEAR), Some(NEAR)), (Some(FAR), Some(NEAR), None)] {
            let shapes = group(clip, vec![art(1, None), art(2, None)]);
            let mut clipped = group(None, vec![shapes, art(3, inside)]);
            clipped.set_clips(true);
            assert_eq!(shared_by_all([&clipped]), shared, "{clip:?} {inside:?}");
        }
        // Inside another group, the members also clip to where they overlap. A shape beside their group
        // needs options of its own.
        for (inside, beside, shared) in [(Some(NEAR), None, Some(NEAR)), (None, None, None), (Some(NEAR), Some(art(5, None)), None)] {
            let mut inner = group(None, vec![art(1, inside), art(2, None)]);
            inner.extras_mut().clip_intersect = true;
            let shapes = std::iter::once(inner).chain(beside).collect();
            let mut clipped = group(None, vec![group(None, shapes), art(3, None)]);
            clipped.set_clips(true);
            assert_eq!(shared_by_all([&clipped]), shared, "{inside:?}");
        }
    }

    /// Adds `count` copies of area type `t` under it, as one edit.
    fn copy_type(s: &mut Session, t: u64, count: usize) {
        s.edit("Copy Type", |d, _| {
            let (parent, at, _) = d.position(NodeId(t)).unwrap();
            let text = d.node(NodeId(t)).cloned().unwrap();
            for _ in 0..count {
                let mut copy = text.clone();
                copy.id = d.alloc_id();
                d.insert(parent, at, copy)?;
            }
            Ok(())
        })
        .unwrap();
    }

    /// With so much area type below that wrapping it around the new art is past the wrap work limit,
    /// Object Mosaic and Vector Halftone still make their art, without the options and with a warning.
    #[test]
    fn art_that_too_much_type_would_wrap_around_is_made_without_the_options() {
        let commands = [
            ("object.createObjectMosaic", json!({"columns": 60, "rows": 40, "deleteRaster": true})),
            ("object.vectorHalftone", json!({"frequency": 24})),
        ];
        for (command, params) in commands {
            let make = |copies: usize| {
                let (mut s, t) = page();
                image(&mut s, Some(NEAR));
                copy_type(&mut s, t, copies);
                let made = run(&mut s, command, params.clone());
                assert_warns(&made, copies > 0, command);
                node(&s, made["id"].as_u64().unwrap())
            };
            let one = make(0);
            assert_eq!(one.extras().wrap, Some(NEAR), "{command}");
            let many = make(MAX_WRAP_WORK / wrap_outline_units(&one) + 1);
            assert!(wraps(&many).is_empty(), "{command}");
            assert_eq!(many.children().map(Vec::len), one.children().map(Vec::len), "{command}");
        }
    }

    /// Type goes on running around the part of a flattened wrap object that lies under opaque art
    /// when another part of the object shows.
    #[test]
    fn a_flattened_wrap_object_keeps_its_text_wrap_under_opaque_art() {
        let (mut s, t) = page();
        let parts = [[0, 100, 100, 100], [0, 250, 100, 50]].map(|at| rectangle(&mut s, at, "#336699", true, None));
        run(&mut s, "select.set", json!({"ids": parts}));
        let wrapped = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "object.textWrap.make", json!({"ids": [wrapped], "offset": NEAR.offset}));
        let cover = rectangle(&mut s, [0, 90, 150, 120], "#cc3300", false, None);
        let before = lines(&s, t);
        assert_eq!(starts(&s, t), [106]);
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [wrapped, cover]}));
        assert_eq!(made["ids"].as_array().map(Vec::len), Some(1));
        let flat = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!(wraps(&flat), [(NEAR, [0, 100, 100, 300])]);
        // The opaque art is whole, and the covered part paints nothing.
        let mut painted = vec![];
        flat.walk(&mut |n| {
            if n.path_data().is_some() && n.appearance.items.iter().any(|i| !i.paint().is_none()) {
                painted.extend(n.geometric_bounds().map(|b| [b.x0, b.y0, b.x1, b.y1].map(|v| v.round() as i64)));
            }
        });
        assert_eq!(painted, [[0, 90, 150, 210], [0, 250, 100, 300]]);
        assert_eq!(lines(&s, t), before);
    }

    /// How many paths in `n` paint nothing.
    fn unpainted(n: &Node) -> usize {
        let mut count = 0;
        n.walk(&mut |c| count += usize::from(c.path_data().is_some() && c.appearance.items.iter().all(|i| i.paint().is_none())));
        count
    }

    /// When wrapping the type around flattened art is past the work limit, the art has no options, the
    /// covered part of the wrap object is left out and the command warns. An unpainted wrap object that
    /// flattening keeps is not changed. One undo puts back the objects and the lines of type.
    #[test]
    fn flattened_art_past_the_work_limit_has_no_text_wrap_and_no_covered_parts() {
        for (limit, kept) in [(MAX_WRAP_WORK, true), (0, false)] {
            let (mut s, t) = page();
            let parts = [[0, 100, 100, 100], [0, 250, 100, 50]].map(|at| rectangle(&mut s, at, "#336699", true, None));
            run(&mut s, "select.set", json!({"ids": parts}));
            let wrapped = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
            run(&mut s, "object.textWrap.make", json!({"ids": [wrapped], "offset": NEAR.offset}));
            let cover = rectangle(&mut s, [0, 90, 150, 120], "#cc3300", false, None);
            let frame = rectangle(&mut s, [350, 300, 50, 50], "#cc3300", false, Some(FAR));
            run(&mut s, "paint.setFill", json!({"none": true}));
            let ids = [wrapped, cover, frame];
            let (before, originals) = (lines(&s, t), ids.map(|id| node(&s, id)));
            assert_eq!(starts(&s, t), [106]);
            let made = {
                let _limit = FitLimit::set(limit);
                run(&mut s, "object.flattenTransparency", json!({"ids": ids}))
            };
            assert_eq!(made["ids"][1], json!(frame), "{limit}");
            assert_eq!(node(&s, frame), originals[2], "{limit}");
            let flat = node(&s, made["ids"][0].as_u64().unwrap());
            assert_eq!(wraps(&flat), if kept { vec![(NEAR, [0, 100, 100, 300])] } else { vec![] }, "{limit}");
            assert_eq!(unpainted(&flat), usize::from(kept), "{limit}");
            let mut empty_groups = 0;
            flat.walk(&mut |n| empty_groups += usize::from(n.children().is_some_and(Vec::is_empty)));
            assert_eq!(empty_groups, 0, "{limit}");
            assert_eq!(starts(&s, t), if kept { vec![106] } else { vec![] }, "{limit}");
            assert_warns(&made, !kept, &format!("{limit}"));
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(ids.map(|id| node(&s, id)), originals, "{limit}");
            assert_eq!(lines(&s, t), before, "{limit}");
        }
    }

    /// Past the work limit, the paths that are in new art only for type to run around go with its
    /// options, and its other unpainted paths stay.
    #[test]
    fn only_the_paths_made_for_type_to_run_around_go_with_the_options() {
        for (limit, kept) in [(MAX_WRAP_WORK, true), (0, false)] {
            let (s, t) = page();
            let before = Document::clone(&s.doc().unwrap().doc);
            let mut d = before.clone();
            let [covered, other, piece, id] = [(); 4].map(|()| d.alloc_id());
            let mut art = group(Some(NEAR), [covered, other, piece].map(|id| square(id.0, None)).into());
            art.id = id;
            let (parent, at, _) = d.position(NodeId(t)).unwrap();
            d.insert(parent, at + 1, art).unwrap();
            let _limit = FitLimit::set(limit);
            assert_eq!(drop_costly_wraps(&before, &mut d, &[id], &HashSet::from([covered])), !kept, "{limit}");
            let art = d.node(id).unwrap();
            assert_eq!(art.extras().wrap, kept.then_some(NEAR), "{limit}");
            let members: Vec<NodeId> = art.children().unwrap().iter().map(|c| c.id).collect();
            assert_eq!(members, if kept { vec![covered, other, piece] } else { vec![other, piece] }, "{limit}");
        }
    }

    /// Stroke outlines keep wrap options within the outline limit and warn once when they grow past it.
    #[test]
    fn kept_stroke_outlines_report_dropped_text_wrap() {
        for (count, wrapped, kept) in [(100, true, true), (4500, true, false), (4500, false, false)] {
            let (mut s, _) = page();
            let ids = [(); 2].map(|()| rectangle(&mut s, [0, 100, 100, 100], "#336699", false, None));
            s.edit("Add Strokes", |d, _| {
                for id in ids {
                    let n = d.node_mut(NodeId(id)).unwrap();
                    let paths = (0..count).map(|i| {
                        let y = f64::from(i) * 3.0;
                        craft_geom::SubPath::polyline(&[craft_geom::Point::new(0.0, y), craft_geom::Point::new(100.0, y)], false)
                    });
                    *n.path_data_mut().unwrap() = craft_geom::PathData::new(paths.collect());
                    n.appearance = vectorcraft_doc::Appearance::basic(
                        vectorcraft_color::Paint::None,
                        vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                        1.0,
                    )
                    .into();
                    n.extras_mut().wrap = wrapped.then_some(NEAR);
                }
                Ok(())
            })
            .unwrap();
            let made = run(&mut s, "object.flattenTransparency", json!({"ids": ids, "strokesToOutlines": true}));
            assert_warns(&made, wrapped && !kept, &format!("{count} {wrapped}"));
            let made = made["ids"].as_array().unwrap();
            assert_eq!(made.len(), ids.len());
            for id in made {
                let outlined = node(&s, id.as_u64().unwrap());
                assert_eq!(outlined.extras().wrap, (wrapped && kept).then_some(NEAR));
                assert_eq!(wrap_outline_units(&outlined) <= MAX_TAKEN_WRAP, kept);
            }
        }
    }

    /// One path of `count` triangles 4 pt wide, apart from each other.
    fn triangles(count: usize) -> craft_geom::PathData {
        let triangle = |i: usize| {
            let (x, y) = ((i % 100) as f64 * 5.0, (i / 100) as f64 * 5.0);
            let corners = [(0.0, 0.0), (4.0, 0.0), (2.0, 4.0)].map(|(dx, dy)| craft_geom::Point::new(x + dx, y + dy));
            craft_geom::SubPath::polyline(&corners, true)
        };
        craft_geom::PathData::new((0..count).map(triangle).collect())
    }

    /// [`triangles`] filled with black.
    fn filled(d: &mut Document, count: usize) -> Node {
        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        Node::path(d.alloc_id(), triangles(count), vectorcraft_doc::Appearance::basic(black, vectorcraft_color::Paint::None, 0.0))
    }

    /// `count` lines 100 pt long in one path, stroked with black. An outline of it has at least five
    /// anchors and subpaths for each line, and the lines themselves have none for type to wrap around.
    fn stroked(d: &mut Document, count: usize) -> Node {
        let line = |i: usize| {
            let y = i as f64 * 3.0;
            craft_geom::SubPath::polyline(&[craft_geom::Point::new(0.0, y), craft_geom::Point::new(100.0, y)], false)
        };
        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let look = vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, black, 1.0);
        Node::path(d.alloc_id(), craft_geom::PathData::new((0..count).map(line).collect()), look)
    }

    /// [`filled`] with four fills, which expand into four paths.
    fn four_fills(d: &mut Document, count: usize) -> Node {
        let mut n = filled(d, count);
        let fill = n.appearance.items[0].clone();
        n.appearance.items = vec![fill; 4];
        n
    }

    /// A new document with the objects `make` gives, each with the options [`NEAR`], and their ids.
    /// They are selected.
    fn wrapped(make: impl FnOnce(&mut Document) -> Vec<Node>) -> (Session, Vec<u64>) {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 600, "height": 600}));
        let ids = s
            .edit("Add", |d, sel| {
                let layer = d.default_layer();
                let mut ids = vec![];
                for mut n in make(d) {
                    n.extras_mut().wrap = Some(NEAR);
                    ids.push(d.insert(layer, 0, n)?);
                }
                sel.set(ids.iter().copied());
                Ok(ids)
            })
            .unwrap();
        (s, ids.iter().map(|id| id.0).collect())
    }

    /// The options of each object directly in the layer of `s`.
    fn top_wraps(s: &Session) -> Vec<Option<TextWrap>> {
        s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.extras().wrap).collect()
    }

    /// Outline Stroke, Expand, Expand Appearance, Expand Brush Strokes and Delete Brush with Expand Strokes warn once when
    /// the outlines of both selected objects are past the limit, and neither has the options.
    /// Within the limit both keep them, without a warning.
    #[test]
    fn expanded_strokes_and_fills_past_the_outline_limit_warn_once() {
        type Make = fn(&mut Document, usize) -> Node;
        let oval = "10 pt. Oval";
        let cases: [(&str, Value, Make, usize); _] = [
            ("object.path.outlineStroke", json!({}), stroked, 4500),
            ("object.expand", json!({"object": false, "fill": false}), stroked, 4500),
            ("effect.expandAppearance", json!({}), four_fills, 1300),
            ("object.expandBrush", json!({}), filled, 4500),
            ("brush.delete", json!({"name": oval, "expandStrokes": true}), four_fills, 1300),
        ];
        for (command, params, art, past) in cases {
            for (count, kept) in [(10, true), (past, false)] {
                let (mut s, ids) = wrapped(|d| [(); 2].map(|()| art(d, count)).into());
                if ["object.expandBrush", "brush.delete"].contains(&command) {
                    run(&mut s, "brush.apply", json!({"name": oval, "ids": ids}));
                }
                let made = run(&mut s, command, params.clone());
                assert_eq!(top_wraps(&s), [kept.then_some(NEAR); 2], "{command} {count}");
                assert_warns(&made, !kept, &format!("{command} {count}"));
            }
        }
    }

    /// Expand Brush Strokes moves the options of a path or compound shape to the group of its brush art,
    /// which has them once. When wrapping the type below around the brush art is too much work, no object has
    /// them, and the command warns.
    #[test]
    fn expanded_brush_strokes_have_the_text_wrap_of_their_object_once() {
        for compound in [false, true] {
            for (limit, kept) in [(MAX_WRAP_WORK, true), (20, false)] {
                let case = format!("compound shape {compound}, {limit}");
                let (mut s, t) = page();
                let mut id = rectangle(&mut s, [0, 100, 100, 100], "#336699", false, None);
                if compound {
                    let other = rectangle(&mut s, [50, 100, 100, 100], "#336699", false, None);
                    run(&mut s, "select.set", json!({"ids": [id, other]}));
                    id = run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap();
                    run(&mut s, "paint.setFill", json!({"color": "#336699", "ids": [id]}));
                }
                run(&mut s, "brush.apply", json!({"name": "10 pt. Oval", "ids": [id]}));
                run(&mut s, "object.textWrap.make", json!({"ids": [id], "offset": NEAR.offset}));
                let made = {
                    let _limit = FitLimit::set(limit);
                    run(&mut s, "object.expandBrush", json!({"ids": [id]}))
                };
                let group = node(&s, made["ids"][0].as_u64().unwrap());
                assert!(group.children().is_some_and(|children| children.len() > 1), "{case}: the filled shape and its brush art");
                let found: Vec<TextWrap> = wraps(&group).into_iter().map(|(wrap, _)| wrap).collect();
                assert_eq!((group.extras().wrap, found), (kept.then_some(NEAR), if kept { vec![NEAR] } else { vec![] }), "{case}");
                assert_eq!(starts(&s, t).is_empty(), !kept, "{case}");
                assert_warns(&made, !kept, &case);
            }
        }
    }

    /// Expand Appearance and Delete Brush with Expand Strokes finish when wrapping the type below around the
    /// brush art is too much work. The art then has no options, and the command warns.
    #[test]
    fn brush_art_of_expand_appearance_and_delete_brush_drops_a_text_wrap_past_the_work_limit() {
        for command in ["effect.expandAppearance", "brush.delete"] {
            for (limit, kept) in [(MAX_WRAP_WORK, true), (20, false)] {
                let case = format!("{command}, {limit}");
                let (mut s, t) = page();
                let id = rectangle(&mut s, [0, 100, 100, 100], "#336699", false, None);
                run(&mut s, "brush.apply", json!({"name": "10 pt. Oval", "ids": [id]}));
                run(&mut s, "object.textWrap.make", json!({"ids": [id], "offset": NEAR.offset}));
                let params = if command == "brush.delete" { json!({"name": "10 pt. Oval", "expandStrokes": true}) } else { json!({"ids": [id]}) };
                let made = {
                    let _limit = FitLimit::set(limit);
                    run(&mut s, command, params)
                };
                let group = node(&s, id);
                assert!(group.children().is_some_and(|children| children.len() > 1), "{case}: the filled shape and its brush art");
                let found: Vec<TextWrap> = wraps(&group).into_iter().map(|(wrap, _)| wrap).collect();
                assert_eq!(found, kept.then_some(NEAR).into_iter().collect::<Vec<_>>(), "{case}");
                assert_eq!(starts(&s, t).is_empty(), !kept, "{case}");
                assert_warns(&made, !kept, &case);
            }
        }
    }

    /// Type can only run closer to a group when its pieces are few enough to join. The commands that expand
    /// brush strokes keep a negative offset up to that size and drop the options with a warning past it.
    #[test]
    fn expanded_brush_strokes_drop_a_negative_offset_when_their_pieces_are_too_many_to_join() {
        let wrap = TextWrap { offset: -2.0, invert: false };
        let oval = "10 pt. Oval";
        let commands = [
            ("object.expandBrush", json!({})),
            ("effect.expandAppearance", json!({})),
            ("brush.delete", json!({"name": oval, "expandStrokes": true})),
        ];
        for (command, params) in commands {
            // The art of 100 triangles is too large to join, and within the limit for keeping other options.
            for (count, kept) in [(1, true), (100, false)] {
                let case = format!("{command}, {count}");
                let (mut s, ids) = wrapped(|d| vec![filled(d, count)]);
                run(&mut s, "brush.apply", json!({"name": oval, "ids": ids}));
                run(&mut s, "object.textWrap.options", json!({"ids": ids, "offset": wrap.offset, "invert": wrap.invert}));
                let made = run(&mut s, command, params.clone());
                let group = s.doc().unwrap().doc.layers[0].children().unwrap()[0].clone();
                let children = group.children().unwrap();
                assert!(children.len() > 1, "{case}: the filled triangles and their brush art");
                let units = wrap_outline_units(&group);
                assert!(units < MAX_TAKEN_WRAP, "{case}: {units}");
                assert_eq!(units <= 800, kept, "{case}: {units}");
                assert_eq!(top_wraps(&s), [kept.then_some(wrap)], "{case}");
                assert_eq!(children.iter().filter(|child| child.holds_text_wrap()).count(), 0, "{case}");
                assert_warns(&made, !kept, &case);
            }
        }
    }

    /// Expand Appearance with Global Edit on gives the art to the other members too. When wrapping the type
    /// below around all of it is too much work, it finishes, members lose their options and the command warns.
    #[test]
    fn global_edit_peers_of_expanded_brush_art_drop_a_text_wrap_past_the_work_limit() {
        for (limit, expected) in [(MAX_WRAP_WORK, Some(2)), (320, None), (160, None), (80, None), (40, None), (20, Some(0))] {
            let (mut s, t) = page();
            let ids = [0, 200].map(|x| rectangle(&mut s, [x, 100, 100, 100], "#336699", false, None));
            run(&mut s, "brush.apply", json!({"name": "10 pt. Oval", "ids": ids}));
            run(&mut s, "object.textWrap.make", json!({"ids": ids, "offset": NEAR.offset}));
            run(&mut s, "select.set", json!({"ids": [ids[0]]}));
            assert_eq!(run(&mut s, "select.globalEdit", json!({}))["count"], 2, "{limit}");
            let made = {
                let _limit = FitLimit::set(limit);
                run(&mut s, "effect.expandAppearance", json!({"ids": [ids[0]]}))
            };
            let groups = ids.map(|id| node(&s, id));
            let pieces = groups.each_ref().map(|g| g.children().map_or(0, Vec::len));
            assert!(pieces[0] > 1, "{limit}: the filled shape and its brush art");
            assert_eq!(pieces[1], pieces[0], "{limit}: the other member has the same art");
            let kept = groups.iter().filter(|g| g.extras().wrap == Some(NEAR)).count();
            if let Some(expected) = expected {
                assert_eq!(kept, expected, "{limit}");
                assert_eq!(starts(&s, t).is_empty(), expected == 0, "{limit}");
            }
            assert_warns(&made, kept < 2, &format!("{limit}"));
        }
    }

    /// Expand Appearance finishes when wrapping the type below around the art of both Global Edit members is
    /// one unit past what an edit has room for: one member loses its options.
    #[test]
    fn expand_appearance_finishes_when_the_art_of_both_global_edit_members_is_too_much_work() {
        let expand = |limit: usize| {
            let (mut s, _) = page();
            let ids = [0, 200].map(|x| rectangle(&mut s, [x, 100, 100, 100], "#336699", false, None));
            run(&mut s, "brush.apply", json!({"name": "10 pt. Oval", "ids": ids}));
            run(&mut s, "object.textWrap.make", json!({"ids": ids, "offset": NEAR.offset}));
            run(&mut s, "select.set", json!({"ids": [ids[0]]}));
            assert_eq!(run(&mut s, "select.globalEdit", json!({}))["count"], 2, "{limit}");
            let before = s.doc().unwrap().doc.clone();
            let made = {
                let _limit = FitLimit::for_edits(limit);
                run(&mut s, "effect.expandAppearance", json!({"ids": [ids[0]]}))
            };
            let kept = ids.into_iter().filter(|id| node(&s, *id).extras().wrap == Some(NEAR)).count();
            assert_warns(&made, kept < 2, &format!("{limit}"));
            (kept, changed_wrap_copy_units(&before, &s.doc().unwrap().doc))
        };
        let (kept, both) = expand(MAX_WRAP_WORK);
        assert_eq!(kept, 2);
        assert_eq!([expand(both).0, expand(both - 1).0], [2, 1]);
    }

    /// Object > Expand takes the options off a group when a step after the one that expands its gradient mesh
    /// makes its outline too much work to wrap type around. The pieces of the mesh then overlap, and they meet
    /// while the group has the options. The other Global Edit member keeps its options, and its mesh or, when it
    /// is expanded too, the pieces that meet.
    #[test]
    fn mesh_pieces_overlap_when_a_later_step_of_expand_takes_off_the_text_wrap() {
        let expand = |both: bool, stroke: bool, limit: usize| {
            let (mut s, _) = page();
            let members = [0, 200].map(|x| {
                let filled = rectangle(&mut s, [x, 100, 80, 80], "#336699", false, None);
                let stroked = rectangle(&mut s, [x + 90, 100, 20, 80], "#336699", false, None);
                run(&mut s, "paint.setFill", json!({"none": true}));
                run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
                run(&mut s, "select.set", json!({"ids": [filled, stroked]}));
                let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
                run(&mut s, "object.textWrap.make", json!({"ids": [group], "offset": NEAR.offset}));
                (group, filled)
            });
            let [(group, mesh), (peer, _)] = members;
            run(&mut s, "select.set", json!({"ids": [group]}));
            assert_eq!(run(&mut s, "select.globalEdit", json!({}))["count"], 2);
            run(&mut s, "select.set", json!({"ids": [mesh]}));
            run(&mut s, "object.mesh.create", json!({"rows": 2, "cols": 2, "appearance": "center"}));
            let cuts = members.map(|(_, mesh)| {
                let NodeKind::Mesh(m) = node(&s, mesh).kind else { panic!("a gradient mesh") };
                let [meeting, overlapping] = [m.pieces(8), m.overlapping_pieces(8)].map(|pieces| outlines(&mesh_piece_nodes(&m, pieces)));
                assert_ne!(meeting, overlapping);
                [meeting, overlapping]
            });
            run(&mut s, "select.set", json!({"ids": if both { vec![group, peer] } else { vec![group] }}));
            let before = s.doc().unwrap().doc.clone();
            let made = {
                let _limit = FitLimit::for_edits(limit);
                run(&mut s, "object.expand", json!({"fill": false, "stroke": stroke}))
            };
            let kept = members.map(|(group, _)| node(&s, group).extras().wrap == Some(NEAR));
            let case = format!("both {both}, stroke {stroke}, {limit}");
            assert_warns(&made, kept.contains(&false), &case);
            assert!(both || kept[1], "{case}: the member that is not expanded");
            for (at, ((_, mesh), [meeting, overlapping])) in members.into_iter().zip(cuts).enumerate() {
                let n = node(&s, mesh);
                assert_eq!(n.children().is_some(), both || at == 0, "{case}: member {at} is expanded");
                if let Some(children) = n.children() {
                    let pieces: Vec<Node> = children.iter().map(|c| (**c).clone()).collect();
                    assert_eq!(outlines(&pieces), if kept[at] { meeting } else { overlapping }, "{case}: member {at}");
                }
            }
            let units = changed_wrap_copy_units(&before, &s.doc().unwrap().doc);
            run(&mut s, "edit.undo", json!({}));
            assert!(matches!(node(&s, mesh).kind, NodeKind::Mesh(_)), "{case}: undone in one step");
            (kept.into_iter().filter(|kept| *kept).count(), units)
        };
        for both in [false, true] {
            let (kept, limit) = expand(both, false, MAX_WRAP_WORK);
            assert_eq!(kept, 2, "both {both}");
            let kept = [(false, limit), (true, MAX_WRAP_WORK), (true, limit)].map(|(stroke, limit)| expand(both, stroke, limit).0);
            assert_eq!(kept, [2, 2, 1], "both {both}");
        }
    }

    /// The outline of each of `pieces`.
    fn outlines(pieces: &[Node]) -> Vec<craft_geom::PathData> {
        pieces.iter().filter_map(|n| n.path_data().cloned()).collect()
    }

    /// A Global Edit member loses a negative offset with the art it gets when that art has too many pieces to
    /// join, as the expanded member does.
    #[test]
    fn global_edit_peers_drop_a_negative_offset_when_the_pieces_are_too_many_to_join() {
        let wrap = TextWrap { offset: -2.0, invert: false };
        for (count, kept) in [(1, true), (100, false)] {
            let (mut s, ids) = wrapped(|d| vec![filled(d, count), filled(d, count)]);
            run(&mut s, "brush.apply", json!({"name": "10 pt. Oval", "ids": ids}));
            run(&mut s, "object.textWrap.options", json!({"ids": ids, "offset": wrap.offset, "invert": wrap.invert}));
            run(&mut s, "select.set", json!({"ids": [ids[0]]}));
            assert_eq!(run(&mut s, "select.globalEdit", json!({}))["count"], 2, "{count}");
            let made = run(&mut s, "effect.expandAppearance", json!({"ids": [ids[0]]}));
            assert_eq!(top_wraps(&s), [kept.then_some(wrap); 2], "{count}");
            assert_warns(&made, !kept, &format!("{count}"));
        }
    }

    /// Outline Stroke, Create Outlines, Break Link, Delete Symbol and Expand finish when the art they make in
    /// a group with a text wrap is one unit past what an edit has room for. The group then has no options, and
    /// the command warns.
    #[test]
    fn a_group_around_new_art_drops_a_text_wrap_past_the_work_limit() {
        type Member = fn(&mut Session) -> u64;
        let stroked: Member = |s| {
            let id = rectangle(s, [100, 100, 40, 40], "#336699", false, None);
            run(s, "paint.setFill", json!({"none": true}));
            run(s, "paint.setStroke", json!({"color": "#000000"}));
            id
        };
        let headline: Member = |s| run(s, "text.create", json!({"x": 140, "y": 200, "text": "HH", "size": 90}))["id"].as_u64().unwrap();
        let instance: Member = |s| {
            let ids = [100, 130].map(|x| rectangle(s, [x, 100, 20, 20], "#336699", false, None));
            run(s, "symbol.new", json!({"ids": ids, "name": "Dot"}))["id"].as_u64().unwrap()
        };
        let cases: [(&str, Value, Member); _] = [
            ("object.path.outlineStroke", json!({}), stroked),
            ("object.expand", json!({"object": false, "fill": false}), stroked),
            ("type.createOutlines", json!({}), headline),
            ("object.expand", json!({"fill": false, "stroke": false}), headline),
            ("symbol.breakLink", json!({}), instance),
            ("symbol.delete", json!({"name": "Dot"}), instance),
            ("object.expand", json!({"fill": false, "stroke": false}), instance),
        ];
        for (command, params, member) in cases {
            let edit = |limit: usize| {
                let (mut s, t) = page();
                let filled = rectangle(&mut s, [0, 100, 50, 50], "#336699", false, None);
                let other = member(&mut s);
                run(&mut s, "select.set", json!({"ids": [filled, other]}));
                let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
                run(&mut s, "object.textWrap.make", json!({"ids": [group], "offset": NEAR.offset}));
                run(&mut s, "select.set", json!({"ids": [other]}));
                let before = s.doc().unwrap().doc.clone();
                let made = {
                    let _limit = FitLimit::for_edits(limit);
                    run(&mut s, command, params.clone())
                };
                let wrap = node(&s, group).extras().wrap;
                let case = format!("{command} {params}, {limit}");
                assert_warns(&made, wrap.is_none(), &case);
                assert_eq!(starts(&s, t).is_empty(), wrap.is_none(), "{case}");
                (wrap, changed_wrap_copy_units(&before, &s.doc().unwrap().doc))
            };
            let (kept, units) = edit(MAX_WRAP_WORK);
            assert_eq!(kept, Some(NEAR), "{command} {params}");
            assert_eq!([edit(units).0, edit(units - 1).0], [Some(NEAR), None], "{command} {params}");
        }
    }

    /// Adds the object that `make` gives to the document of `s`.
    fn insert(s: &mut Session, make: impl FnOnce(&mut Document) -> Node) -> u64 {
        let add = |d: &mut Document, _: &mut vectorcraft_doc::Selection| -> crate::Result<NodeId> {
            let n = make(d);
            let layer = d.default_layer();
            Ok(d.insert(layer, 0, n)?)
        };
        s.edit("Add", add).unwrap().0
    }

    /// The commands that make other art of one object keep a negative offset, of the object or of a group around
    /// it, while the pieces are few enough to join. Past that size they drop it with a warning.
    #[test]
    fn new_art_with_too_many_pieces_to_join_drops_a_negative_offset_on_it_or_around_it() {
        type Make = fn(&mut Session, bool) -> u64;
        let stroked: Make = |s, many| {
            insert(s, |d| {
                let black = || vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
                let look = vectorcraft_doc::Appearance::basic(black(), black(), 0.2);
                Node::path(d.alloc_id(), triangles(if many { 100 } else { 1 }), look)
            })
        };
        let fills: Make = |s, many| insert(s, |d| four_fills(d, if many { 60 } else { 1 }));
        let headline: Make = |s, many| {
            let text = if many { "word ".repeat(20) } else { "HH".into() };
            run(s, "text.create", json!({"x": 0, "y": 20, "text": text, "size": 12}))["id"].as_u64().unwrap()
        };
        let instance: Make = |s, many| {
            insert(s, |d| {
                let parts = [(); 2].map(|()| std::sync::Arc::new(filled(d, if many { 101 } else { 1 })));
                let art = Node::group(d.alloc_id(), parts.to_vec());
                instance_of(d, art)
            })
        };
        let repeat: Make = |s, many| {
            let source = insert(s, |d| filled(d, if many { 100 } else { 1 }));
            run(s, "select.set", json!({"ids": [source]}));
            run(s, "object.repeat.grid", json!({"rows": 2, "cols": 2}));
            s.doc().unwrap().selection.objects[0].0
        };
        let cases: [(&str, Value, Make); _] = [
            ("object.path.outlineStroke", json!({}), stroked),
            ("object.expand", json!({"object": false, "fill": false}), stroked),
            ("effect.expandAppearance", json!({}), fills),
            ("type.createOutlines", json!({}), headline),
            ("symbol.breakLink", json!({}), instance),
            ("symbol.delete", json!({"name": "Big"}), instance),
            ("object.expand", json!({"fill": false, "stroke": false}), instance),
            ("object.repeat.expand", json!({}), repeat),
        ];
        let wrap = TextWrap { offset: -2.0, invert: false };
        for (command, params, make) in cases {
            for (around, many) in [(false, false), (false, true), (true, false), (true, true)] {
                let case = format!("{command} {params}, group around it {around}, many pieces {many}");
                let mut s = Session::new();
                run(&mut s, "file.new", json!({"width": 600, "height": 600}));
                let id = make(&mut s, many);
                let mut wrapped = id;
                if around {
                    let other = rectangle(&mut s, [500, 500, 20, 20], "#336699", false, None);
                    run(&mut s, "select.set", json!({"ids": [id, other]}));
                    wrapped = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
                }
                run(&mut s, "object.textWrap.make", json!({"ids": [wrapped], "offset": wrap.offset}));
                assert!(wrap_outline_units(&node(&s, wrapped)) <= 800, "{case}: the source can be joined");
                run(&mut s, "select.set", json!({"ids": [id]}));
                let made = run(&mut s, command, params.clone());
                assert_eq!(top_wraps(&s), [(!many).then_some(wrap)], "{case}");
                let top = s.doc().unwrap().doc.layers[0].children().unwrap()[0].clone();
                assert_eq!(wrap_outline_units(&top) > 800, many, "{case}");
                assert_warns(&made, many, &case);
            }
        }
    }

    #[test]
    fn expand_appearance_fits_the_sibling_exposed_when_its_group_loses_a_negative_offset() {
        let (mut s, _) = page();
        let wrap = TextWrap { offset: -2.0, invert: false };
        let (group, member, sibling) = s
            .edit("Add", |d, _| {
                let member = four_fills(d, 60);
                let mut sibling = filled(d, 1);
                sibling.extras_mut().wrap = Some(NEAR);
                let (member_id, sibling_id) = (member.id, sibling.id);
                let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(member), std::sync::Arc::new(sibling)]);
                group.extras_mut().wrap = Some(wrap);
                let layer = d.default_layer();
                let end = d.children(layer).unwrap().len();
                Ok((d.insert(layer, end, group)?, member_id, sibling_id))
            })
            .unwrap();
        run(&mut s, "select.set", json!({"ids": [member.0]}));
        let made = {
            let _limit = FitLimit::for_edits(0);
            run(&mut s, "effect.expandAppearance", json!({}))
        };
        assert!(wrap_outline_units(&node(&s, group.0)) > 800);
        assert_eq!(node(&s, group.0).extras().wrap, None);
        assert_eq!(node(&s, sibling.0).extras().wrap, None);
        assert_warns(&made, true, "Expand Appearance");
    }

    /// Deleting a symbol with the one nested in it expands the outer instance and then the inner one. The group
    /// that the first round makes loses a negative offset when the second gives it too many pieces.
    #[test]
    fn deleting_nested_symbols_drops_a_negative_offset_of_the_group_between_them() {
        let wrap = TextWrap { offset: -2.0, invert: false };
        for (count, kept) in [(1, true), (101, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let id = insert(&mut s, |d| {
                let parts = [(); 2].map(|()| std::sync::Arc::new(filled(d, count)));
                let art = Node::group(d.alloc_id(), parts.to_vec());
                let inner = instance_of(d, art);
                let outer = Node::group(d.alloc_id(), vec![std::sync::Arc::new(filled(d, 1)), std::sync::Arc::new(inner)]);
                d.symbols.push(vectorcraft_doc::Symbol { name: "Outer".into(), dynamic: false, art: std::sync::Arc::new(outer) });
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: craft_geom::Affine::IDENTITY })
            });
            run(&mut s, "object.textWrap.make", json!({"ids": [id], "offset": wrap.offset}));
            let made = run(&mut s, "symbol.delete", json!({"names": ["Outer", "Big"]}));
            let top = s.doc().unwrap().doc.layers[0].children().unwrap()[0].clone();
            let units = wrap_outline_units(&top);
            assert_eq!(units <= 800, kept, "{units}");
            assert_eq!(top_wraps(&s), [kept.then_some(wrap)], "{count}");
            assert_warns(&made, !kept, &format!("{count}"));
        }
    }

    /// An instance of a new symbol named Outer, whose art is a group of `count` instances of the symbol Big, a
    /// path of `triangles` triangles. The group has the options `own`. With `shared` it is in a group beside
    /// another triangle with the same options.
    fn outer_instance(d: &mut Document, [count, triangles]: [usize; 2], own: Option<TextWrap>, shared: bool) -> Node {
        let art = filled(d, triangles);
        let mut parts = vec![std::sync::Arc::new(instance_of(d, art))];
        parts.extend((1..count).map(|_| std::sync::Arc::new(instance(d))));
        let mut outer = Node::group(d.alloc_id(), parts);
        outer.extras_mut().wrap = own;
        if shared {
            let mut single = filled(d, 1);
            single.extras_mut().wrap = own;
            outer = Node::group(d.alloc_id(), vec![std::sync::Arc::new(outer), std::sync::Arc::new(single)]);
        }
        d.symbols.push(vectorcraft_doc::Symbol { name: "Outer".into(), dynamic: false, art: std::sync::Arc::new(outer) });
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: craft_geom::Affine::IDENTITY })
    }

    /// An instance counts five anchors and subpaths, and the triangle that takes its place four. Deleting a
    /// symbol with the one nested in it goes by the triangles, also where the nested instances are too many
    /// to join before they expand.
    #[test]
    fn deleting_nested_symbols_measures_the_art_that_is_left() {
        let wrap = TextWrap { offset: -2.0, invert: false };
        for place in ["instance", "group", "symbol", "members"] {
            for (count, kept) in [(170, true), (201, false)] {
                let case = format!("{place}, {count}");
                let mut s = Session::new();
                run(&mut s, "file.new", json!({"width": 600, "height": 600}));
                insert(&mut s, |d| {
                    let shared = place == "members";
                    let mut n = outer_instance(d, [count, 1], shared.then_some(NEAR), shared);
                    if matches!(place, "group" | "symbol") {
                        n = Node::group(d.alloc_id(), vec![std::sync::Arc::new(filled(d, 1)), std::sync::Arc::new(n)]);
                    }
                    n.extras_mut().wrap = Some(wrap);
                    if place != "symbol" {
                        return n;
                    }
                    d.symbols.push(vectorcraft_doc::Symbol { name: "Host".into(), dynamic: false, art: std::sync::Arc::new(n) });
                    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Host".into(), xf: craft_geom::Affine::IDENTITY })
                });
                let made = run(&mut s, "symbol.delete", json!({"names": ["Outer", "Big"]}));
                let d = &s.doc().unwrap().doc;
                let host = d.symbols.iter().find(|symbol| symbol.name == "Host").map(|symbol| &symbol.art);
                let art = host.unwrap_or(&d.layers[0].children().unwrap()[0]);
                let mut instances = 0;
                art.walk(&mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
                assert_eq!(instances, 0, "{case}");
                assert_eq!(wrap_outline_units(art) <= 800, kept, "{case}");
                let found: Vec<TextWrap> = wraps(art).into_iter().map(|(wrap, _)| wrap).collect();
                let expected = match (place, kept) {
                    ("members", true) => vec![wrap, wrap],
                    ("members", false) => vec![NEAR, wrap],
                    (_, true) => vec![wrap],
                    (_, false) => vec![],
                };
                assert_eq!(found, expected, "{case}");
                assert_warns(&made, !kept, &case);
            }
        }
    }

    /// The outline limit goes by the art that is left too, whether nested instances have a larger outline or a
    /// smaller one. Art that cannot follow the options of the instance keeps those that it has in the symbol.
    #[test]
    fn deleting_nested_symbols_gives_options_that_the_art_left_can_have() {
        let inside = TextWrap { offset: -2.0, invert: false };
        let cases = [
            ([MAX_TAKEN_WRAP / 5 + 1, 1], None, NEAR, Some(NEAR)),
            ([1, MAX_TAKEN_WRAP / 4 + 1], None, NEAR, None),
            ([2, 100], Some(NEAR), inside, Some(inside)),
            ([2, 101], Some(NEAR), inside, Some(NEAR)),
        ];
        for ([count, triangles], own, wrap, expected) in cases {
            let case = format!("{count} instances of {triangles} triangles");
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            insert(&mut s, |d| {
                let mut n = outer_instance(d, [count, triangles], own, false);
                n.extras_mut().wrap = Some(wrap);
                n
            });
            let made = run(&mut s, "symbol.delete", json!({"names": ["Outer", "Big"]}));
            let top = s.doc().unwrap().doc.layers[0].children().unwrap()[0].clone();
            assert_eq!(wrap_outline_units(&top), 4 * count * triangles, "{case}");
            assert_eq!(top_wraps(&s), [expected], "{case}");
            assert_warns(&made, expected != Some(wrap), &case);
        }
    }

    /// Break Link keeps the options that the symbol's art has itself when it has too many pieces to join for
    /// those of the instance. When both are the same, the art has none.
    #[test]
    fn symbol_art_with_its_own_options_keeps_them_when_it_cannot_follow_those_of_the_instance() {
        let wrap = TextWrap { offset: -2.0, invert: false };
        for (count, own, expected) in [(1, NEAR, Some(wrap)), (101, NEAR, Some(NEAR)), (1, wrap, Some(wrap)), (101, wrap, None)] {
            let case = format!("{count}, {own:?}");
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let id = insert(&mut s, |d| {
                let parts = [(); 2].map(|()| std::sync::Arc::new(filled(d, count)));
                let mut art = Node::group(d.alloc_id(), parts.to_vec());
                art.extras_mut().wrap = Some(own);
                let mut n = instance_of(d, art);
                n.extras_mut().wrap = Some(wrap);
                n
            });
            run(&mut s, "select.set", json!({"ids": [id]}));
            let made = run(&mut s, "symbol.breakLink", json!({}));
            assert_eq!(top_wraps(&s), [expected], "{case}");
            assert_warns(&made, count > 1, &case);
        }
    }

    /// Type runs into one object of any size, and into the joined area of several only while they are small.
    #[test]
    fn one_large_piece_keeps_a_negative_offset_that_two_drop() {
        let wrap = TextWrap { offset: -2.0, invert: false };
        for (sizes, expected) in [(vec![300], Some(wrap)), (vec![150, 150], None)] {
            let mut d = Document::new(600.0, 600.0);
            let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(filled(&mut d, 1))]);
            group.extras_mut().wrap = Some(wrap);
            let layer = d.default_layer();
            let id = d.insert(layer, 0, group).unwrap();
            let before = d.clone();
            let pieces = sizes.iter().map(|count| std::sync::Arc::new(filled(&mut d, *count))).collect();
            *d.node_mut(id).unwrap().children_mut().unwrap() = pieces;
            assert_eq!(wrap_outline_units(d.node(id).unwrap()), 1200);
            let dropped = drop_unjoined_wraps(&before, &mut d, &[id]);
            assert_eq!(dropped.is_empty(), expected.is_some(), "{sizes:?}");
            assert_eq!(d.node(id).unwrap().extras().wrap, expected, "{sizes:?}");
        }
    }

    /// Expand gives a group around the object more pieces: the art of its gradient or pattern fills, or the
    /// paths of the group's own fill around a symbol instance. Past the size that can be joined, the group
    /// loses a negative offset.
    #[test]
    fn a_group_drops_a_negative_offset_when_expand_adds_too_many_pieces_to_it() {
        type Make = fn(&mut Document, usize) -> Node;
        fn fills(d: &mut Document, count: usize, paint: vectorcraft_color::Paint) -> Node {
            let mut n = filled(d, count);
            n.appearance.set_fill(paint);
            let fill = n.appearance.items[0].clone();
            n.appearance.items = vec![fill; 4];
            Node::group(d.alloc_id(), vec![std::sync::Arc::new(n)])
        }
        let gradients: Make = |d, count| {
            let paint = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
            fills(d, count, vectorcraft_color::Paint::Gradient(Box::new(paint)))
        };
        let patterns: Make = |d, count| {
            let tile = std::sync::Arc::new(filled(d, 1));
            d.patterns.push(vectorcraft_doc::PatternDef {
                tile: craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0),
                ..vectorcraft_doc::PatternDef::new("Triangles", vec![tile])
            });
            fills(d, count, vectorcraft_doc::pattern::pattern_paint("Triangles"))
        };
        let own_paint: Make = |d, count| {
            let art = filled(d, count);
            let parts = vec![std::sync::Arc::new(instance_of(d, art)), std::sync::Arc::new(filled(d, 1))];
            let mut group = Node::group(d.alloc_id(), parts);
            let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
            group.appearance = vectorcraft_doc::Appearance::basic(black, vectorcraft_color::Paint::None, 0.0).into();
            group
        };
        let wrap = TextWrap { offset: -2.0, invert: false };
        let fill = json!({"object": false, "stroke": false});
        let object = json!({"fill": false, "stroke": false});
        let cases: [(&str, &Value, Make, usize); _] =
            [("gradient", &fill, gradients, 60), ("pattern", &fill, patterns, 60), ("own fill", &object, own_paint, 199)];
        for (name, params, make, past) in cases {
            for (count, kept) in [(1, true), (past, false)] {
                let case = format!("{name}, {count}");
                let mut s = Session::new();
                run(&mut s, "file.new", json!({"width": 600, "height": 600}));
                let id = insert(&mut s, |d| {
                    let mut group = make(d, count);
                    group.extras_mut().wrap = Some(wrap);
                    group
                });
                let units = wrap_outline_units(&node(&s, id));
                assert!(units <= 800, "{case}: {units}");
                run(&mut s, "select.set", json!({"ids": [id]}));
                let made = run(&mut s, "object.expand", params.clone());
                assert_eq!(wrap_outline_units(&node(&s, id)) <= 800, kept, "{case}");
                assert_eq!(top_wraps(&s), [kept.then_some(wrap)], "{case}");
                assert_warns(&made, !kept, &case);
            }
        }
    }

    /// Deleting a symbol expands its instances in the art of other symbols too. A group there loses a negative
    /// offset when it then has too many pieces, unless it clips to where its members overlap.
    #[test]
    fn deleting_a_symbol_drops_a_negative_offset_of_a_group_in_another_symbol() {
        let wrap = TextWrap { offset: -2.0, invert: false };
        for (count, overlap, kept) in [(1, false, true), (101, false, false), (101, true, true)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            insert(&mut s, |d| {
                let parts = [(); 2].map(|()| std::sync::Arc::new(filled(d, count)));
                let art = Node::group(d.alloc_id(), parts.to_vec());
                let inner = instance_of(d, art);
                let mut outer = Node::group(d.alloc_id(), vec![std::sync::Arc::new(filled(d, 1)), std::sync::Arc::new(inner)]);
                outer.extras_mut().wrap = Some(wrap);
                if overlap {
                    outer.extras_mut().clip_intersect = true;
                    let children = vec![std::sync::Arc::new(outer), std::sync::Arc::new(filled(d, 1))];
                    outer = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
                }
                d.symbols.push(vectorcraft_doc::Symbol { name: "Outer".into(), dynamic: false, art: std::sync::Arc::new(outer) });
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: craft_geom::Affine::IDENTITY })
            });
            let made = run(&mut s, "symbol.delete", json!({"name": "Big"}));
            let symbols = &s.doc().unwrap().doc.symbols;
            let outer = &symbols.iter().find(|symbol| symbol.name == "Outer").unwrap().art;
            let wrapped = outer.clipping_path().unwrap_or(outer);
            assert_eq!(wrap_outline_units(wrapped) > 800, count > 1);
            assert_eq!(wrapped.extras().wrap, kept.then_some(wrap), "{count}, overlap {overlap}");
            assert_warns(&made, !kept, &format!("{count}, overlap {overlap}"));
        }
    }

    /// Break Link gives the objects that share options in a symbol the instance's instead. One of them with too
    /// many pieces to join for a negative offset keeps its own, and the command warns.
    #[test]
    fn a_wrap_object_in_a_symbol_keeps_its_options_when_it_cannot_follow_those_of_the_instance() {
        let wrap = TextWrap { offset: -2.0, invert: false };
        for (count, taken) in [(1, true), (101, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let id = insert(&mut s, |d| {
                let parts = [(); 2].map(|()| std::sync::Arc::new(filled(d, count)));
                let mut pieces = Node::group(d.alloc_id(), parts.to_vec());
                let mut single = filled(d, 1);
                pieces.extras_mut().wrap = Some(NEAR);
                single.extras_mut().wrap = Some(NEAR);
                let art = Node::group(d.alloc_id(), vec![std::sync::Arc::new(pieces), std::sync::Arc::new(single)]);
                instance_of(d, art)
            });
            run(&mut s, "object.textWrap.make", json!({"ids": [id], "offset": wrap.offset}));
            run(&mut s, "select.set", json!({"ids": [id]}));
            let made = run(&mut s, "symbol.breakLink", json!({}));
            let top = s.doc().unwrap().doc.layers[0].children().unwrap()[0].clone();
            let found: Vec<TextWrap> = wraps(&top).into_iter().map(|(wrap, _)| wrap).collect();
            assert_eq!(found, [if taken { wrap } else { NEAR }, wrap], "{count}");
            assert_warns(&made, !taken, &format!("{count}"));
        }
    }

    /// The options stay on a clipping path that clips to where its members overlap, however many pieces its
    /// members have: type wraps around that one area.
    #[test]
    fn an_overlap_clipping_path_keeps_a_negative_offset_with_many_pieces() {
        let wrap = TextWrap { offset: -2.0, invert: false };
        for (marked, expected) in [(true, Some(wrap)), (false, None)] {
            let mut d = Document::new(600.0, 600.0);
            let members = [(); 2].map(|()| std::sync::Arc::new(filled(&mut d, 1)));
            let mut path = Node::group(d.alloc_id(), members.to_vec());
            path.extras_mut().wrap = Some(wrap);
            path.extras_mut().clip_intersect = marked;
            let id = path.id;
            let art = std::sync::Arc::new(filled(&mut d, 1));
            let mut clip = Node::group(d.alloc_id(), vec![std::sync::Arc::new(path), art]);
            if let NodeKind::Group { clip, .. } = &mut clip.kind {
                *clip = true;
            }
            let layer = d.default_layer();
            d.insert(layer, 0, clip).unwrap();
            let before = d.clone();
            let many = [(); 2].map(|()| std::sync::Arc::new(filled(&mut d, 101)));
            *d.node_mut(id).unwrap().children_mut().unwrap() = many.to_vec();
            let dropped = drop_unjoined_wraps(&before, &mut d, &[id]);
            assert_eq!(dropped, if marked { vec![] } else { vec![id] });
            assert_eq!(d.node(id).unwrap().extras().wrap, expected, "{marked}");
        }
    }

    /// The group around a Global Edit member loses a negative offset with the group around the expanded member.
    #[test]
    fn groups_around_global_edit_members_drop_a_negative_offset_together() {
        let wrap = TextWrap { offset: -2.0, invert: false };
        for (count, kept) in [(1, true), (60, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let members = [(); 2].map(|()| {
                let id = insert(&mut s, |d| four_fills(d, count));
                let other = rectangle(&mut s, [500, 500, 20, 20], "#336699", false, None);
                run(&mut s, "select.set", json!({"ids": [id, other]}));
                let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
                run(&mut s, "object.textWrap.make", json!({"ids": [group], "offset": wrap.offset}));
                (group, id)
            });
            run(&mut s, "select.set", json!({"ids": [members[0].0]}));
            assert_eq!(run(&mut s, "select.globalEdit", json!({}))["count"], 2, "{count}");
            run(&mut s, "select.set", json!({"ids": [members[0].1]}));
            let made = run(&mut s, "effect.expandAppearance", json!({"ids": [members[0].1]}));
            let pieces = members.map(|(_, id)| node(&s, id).children().map_or(0, Vec::len));
            assert_eq!(pieces, [4, 4], "{count}: both members are expanded");
            assert_eq!(top_wraps(&s), [kept.then_some(wrap); 2], "{count}");
            assert_warns(&made, !kept, &format!("{count}"));
        }
    }

    /// Flatten Transparency of a Repeat, or of type that is a source of one, replaces the Repeat with its
    /// copies when it outlines the type. The copies are in a group with the options of the Repeat, unless
    /// wrapping the type below around all their outlines is too much work.
    #[test]
    fn a_flattened_repeat_drops_a_text_wrap_past_the_work_limit() {
        for (limit, kept, whole) in [(MAX_WRAP_WORK, true, false), (60, false, false), (MAX_WRAP_WORK, true, true), (60, false, true)] {
            let case = format!("{limit}, the whole Repeat {whole}");
            let (mut s, _) = page();
            let source = run(&mut s, "text.create", json!({"x": 20, "y": 120, "text": "a", "size": 12}))["id"].as_u64().unwrap();
            let repeat = s
                .edit("Add", |d, _| {
                    let source = d.remove(NodeId(source))?;
                    let spec = vectorcraft_doc::RepeatSpec::grid(vec![std::sync::Arc::new(filled(d, 10)), source], 5.0, 5.0);
                    let mut repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
                    repeat.extras_mut().wrap = Some(NEAR);
                    let layer = d.default_layer();
                    Ok(d.insert(layer, usize::MAX, repeat)?.0)
                })
                .unwrap();
            let made = {
                let _limit = FitLimit::set(limit);
                let id = if whole { repeat } else { source };
                run(&mut s, "object.flattenTransparency", json!({"ids": [id], "textToOutlines": true}))
            };
            let group = node(&s, repeat);
            assert!(matches!(group.kind, NodeKind::Group { .. }), "{case}");
            assert_eq!(group.extras().wrap, kept.then_some(NEAR), "{case}");
            assert_warns(&made, !kept, &case);
        }
    }

    #[test]
    fn covered_paths_go_with_wrap_options_dropped_inside_an_expanded_repeat() {
        let (s, t) = page();
        let mut before = Document::clone(&s.doc().unwrap().doc);
        let (layer, at, _) = before.position(NodeId(t)).unwrap();
        let [repeat, source] = [(); 2].map(|()| before.alloc_id());
        let spec = vectorcraft_doc::RepeatSpec::grid(vec![square(source.0, None).into()], 5.0, 5.0);
        before.insert(layer, at + 1, Node::new(repeat, NodeKind::Repeat(spec))).unwrap();

        for (limit, kept) in [(MAX_WRAP_WORK, true), (0, false)] {
            let mut d = before.clone();
            let [covered, other, wrapped] = [(); 3].map(|()| d.alloc_id());
            let mut around = group(Some(NEAR), vec![square(covered.0, None), square(other.0, None)]);
            around.id = wrapped;
            d.remove(repeat).unwrap();
            d.insert(layer, at + 1, Node::group(repeat, vec![around.into()])).unwrap();

            let _limit = FitLimit::set(limit);
            let (_, dropped) = with_dropped(|| fit_flattened_wraps(&before, &mut d, &[wrapped], &HashSet::from([covered]))).unwrap();
            assert_eq!(dropped, !kept);
            assert_eq!(d.node(wrapped).unwrap().extras().wrap, kept.then_some(NEAR));
            assert_eq!(d.node(covered).is_some(), kept);
            assert!(d.node(other).is_some());
        }
    }

    #[test]
    fn expanded_overlap_clipping_path_keeps_wrap_within_the_outline_limit() {
        let count = 10;
        let past = MAX_TAKEN_WRAP / (4 * count);
        for (nested, (copies, kept)) in [false, true].into_iter().flat_map(|nested| [(1, true), (past, false)].map(|case| (nested, case))) {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let wrapped = s
                .edit("Add", |d, sel| {
                    let triangles = filled(d, count);
                    let bounds = craft_geom::Rect::new(-1.0, -1.0, 50.0, 5.0);
                    let rectangle = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(bounds), Default::default());
                    let mut clip = Node::group(d.alloc_id(), vec![triangles.into(), rectangle.into()]);
                    clip.extras_mut().clip_intersect = true;
                    clip.extras_mut().wrap = Some(NEAR);
                    clip.appearance.effects.push(vectorcraft_doc::Effect {
                        id: "distort.transform".into(),
                        params: json!({"moveV": 10, "copies": copies}),
                        visible: true,
                    });
                    let wrapped = clip.id.0;
                    if nested {
                        let content = filled(d, 1);
                        clip = Node::group(d.alloc_id(), vec![clip.into(), content.into()]);
                        clip.set_clips(true);
                    }
                    let content = filled(d, 1);
                    let mut group = Node::group(d.alloc_id(), vec![clip.into(), content.into()]);
                    group.set_clips(true);
                    let id = d.insert(d.default_layer(), 0, group)?;
                    sel.set([id]);
                    Ok(wrapped)
                })
                .unwrap();
            let made = run(&mut s, "effect.expandAppearance", json!({}));
            let clip = node(&s, wrapped);
            let case = format!("nested={nested}, {copies} copies");
            assert!(clip.path_data().is_some(), "{case}");
            assert_eq!(wrap_outline_units(&clip) <= MAX_TAKEN_WRAP, kept, "{case}");
            assert_eq!(clip.extras().wrap, kept.then_some(NEAR), "{case}");
            assert_warns(&made, !kept, &case);
        }
    }

    /// Expand Appearance puts the stroke of a clipping path in a group around the clip group, and an
    /// effect of the clip group then gives the clip group in it another id. The clipping path keeps its
    /// options within the limit, and past it Expand Appearance warns, with that effect or without it.
    #[test]
    fn expanded_clipping_path_with_a_stroke_warns_when_its_group_has_an_effect() {
        let zig_zag =
            vectorcraft_doc::Effect { id: "distort.zigZag".into(), params: json!({"size": 0.2, "ridges": 3, "points": "corner"}), visible: true };
        let shift = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveV": 10}), visible: true };
        for (count, kept) in [(10, true), (2000, false)] {
            for effects in [vec![], vec![shift.clone()]] {
                let case = format!("{count} triangles, {} effects", effects.len());
                let mut s = Session::new();
                run(&mut s, "file.new", json!({"width": 600, "height": 600}));
                s.edit("Add", |d, sel| {
                    // A compound path: a plain path that is the clipping path itself keeps its effects.
                    let kind = NodeKind::Compound { children: vec![filled(d, count).into()], rule: Default::default() };
                    let mut clip = Node::new(d.alloc_id(), kind);
                    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
                    clip.appearance = vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, black, 0.1).into();
                    clip.appearance.effects = vec![zig_zag.clone()];
                    clip.extras_mut().wrap = Some(NEAR);
                    let content = filled(d, 1);
                    let mut group = Node::group(d.alloc_id(), vec![clip.into(), content.into()]);
                    group.set_clips(true);
                    group.appearance.effects = effects;
                    let layer = d.default_layer();
                    sel.set([d.insert(layer, 0, group)?]);
                    Ok(())
                })
                .unwrap();
                let made = run(&mut s, "effect.expandAppearance", json!({}));
                let mut regions = vec![];
                s.doc().unwrap().doc.layers[0].walk(&mut |n| {
                    if n.clips() {
                        regions.extend(n.clipping_path().cloned());
                    }
                });
                let [region] = regions.as_slice() else { panic!("{case}: one clip group, got {}", regions.len()) };
                assert_eq!(wrap_outline_units(region) <= MAX_TAKEN_WRAP, kept, "{case}");
                assert_eq!(region.extras().wrap, kept.then_some(NEAR), "{case}");
                assert_warns(&made, !kept, &case);
            }
        }
    }

    /// Expand Appearance bakes the effects of a compound clipping path that lies above the art it clips
    /// as it does for one below that art: the region keeps the text wrap options within the limit, and
    /// past it Expand Appearance warns, with a stroke on the clipping path or without paint.
    #[test]
    fn expanded_clipping_path_above_its_art_keeps_wrap_within_the_outline_limit() {
        let zig_zag =
            vectorcraft_doc::Effect { id: "distort.zigZag".into(), params: json!({"size": 0.2, "ridges": 3, "points": "corner"}), visible: true };
        for (count, kept) in [(10, true), (2000, false)] {
            for (index, stroked) in [(0, false), (0, true), (1, false), (1, true)] {
                let case = format!("{count} triangles, clipping path at {index}, stroked={stroked}");
                let mut s = Session::new();
                run(&mut s, "file.new", json!({"width": 600, "height": 600}));
                s.edit("Add", |d, sel| {
                    let member = filled(d, count);
                    let kind = NodeKind::Compound { children: vec![member.into()], rule: Default::default() };
                    let mut clip = Node::new(d.alloc_id(), kind);
                    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
                    let stroke = if stroked { black } else { vectorcraft_color::Paint::None };
                    clip.appearance = vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, stroke, 0.1).into();
                    clip.appearance.effects = vec![zig_zag.clone()];
                    clip.extras_mut().wrap = Some(NEAR);
                    clip.set_clipping_path(true);
                    let mut members = vec![filled(d, 1).into()];
                    members.insert(index, clip.into());
                    let mut group = Node::group(d.alloc_id(), members);
                    group.set_clips(true);
                    assert_eq!(group.clipping_path_index(), Some(index));
                    let layer = d.default_layer();
                    sel.set([d.insert(layer, 0, group)?]);
                    Ok(())
                })
                .unwrap();
                let made = run(&mut s, "effect.expandAppearance", json!({}));
                let mut regions = vec![];
                s.doc().unwrap().doc.layers[0].walk(&mut |n| regions.extend(n.clipping_path().cloned()));
                let [region] = regions.as_slice() else { panic!("{case}: one clip group, got {}", regions.len()) };
                assert!(region.path_data().is_some() && region.appearance.effects.is_empty(), "{case}: the region is baked");
                assert_eq!(wrap_outline_units(region) <= MAX_TAKEN_WRAP, kept, "{case}");
                assert_eq!(region.extras().wrap, kept.then_some(NEAR), "{case}");
                assert_warns(&made, !kept, &case);
            }
        }
    }

    /// Break Link, Delete Symbol and Expand warn once when the art of both instances is past the
    /// limit. An instance deleted with its symbol loses no options, so there is no warning for it.
    #[test]
    fn symbol_art_past_the_outline_limit_warns_once() {
        for (command, params, placed) in [
            ("symbol.breakLink", json!({}), true),
            ("symbol.delete", json!({"name": "Big"}), true),
            ("symbol.delete", json!({"name": "Big", "expandInstances": false}), false),
            ("object.expand", json!({"fill": false, "stroke": false}), true),
        ] {
            for (count, kept) in [(10, true), (MAX_TAKEN_WRAP / 4 + 1, false)] {
                let (mut s, _) = wrapped(|d| {
                    let art = filled(d, count);
                    vec![instance_of(d, art), instance(d)]
                });
                let made = run(&mut s, command, params.clone());
                let expected = if placed { vec![kept.then_some(NEAR); 2] } else { vec![] };
                assert_eq!(top_wraps(&s), expected, "{command} {params} {count}");
                assert_warns(&made, placed && !kept, &format!("{command} {params} {count}"));
            }
        }
    }

    /// An instance of a new symbol named Big of `art`.
    fn instance_of(d: &mut Document, art: Node) -> Node {
        d.symbols.push(vectorcraft_doc::Symbol { name: "Big".into(), dynamic: false, art: std::sync::Arc::new(art) });
        instance(d)
    }

    /// An instance of the symbol named Big.
    fn instance(d: &mut Document) -> Node {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Big".into(), xf: craft_geom::Affine::IDENTITY })
    }

    /// Expand Repeat makes art of each copy of an instance with a sampled color, and so does Flatten
    /// Transparency before it outlines type in the Repeat. Either warns once when the art is past the
    /// limit, and the copies keep the options within it.
    #[test]
    fn repeated_symbol_art_past_the_outline_limit_warns_once() {
        for command in ["object.repeat.expand", "object.flattenTransparency"] {
            for (count, kept) in [(10, true), (MAX_TAKEN_WRAP / 4 + 1, false)] {
                let mut s = Session::new();
                run(&mut s, "file.new", json!({"width": 600, "height": 600}));
                let text = run(&mut s, "text.create", json!({"x": 0, "y": 590, "text": "a", "size": 12}))["id"].as_u64().unwrap();
                let repeat = s
                    .edit("Add", |d, sel| {
                        let text = d.remove(NodeId(text))?;
                        let art = filled(d, count);
                        let mut sampled = instance_of(d, art);
                        sampled.extras_mut().wrap = Some(NEAR);
                        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
                        sampled.extras_mut().repeater_color = Some(Box::new(black));
                        let spec = vectorcraft_doc::RepeatSpec::grid(vec![std::sync::Arc::new(sampled), text], 5.0, 5.0);
                        let layer = d.default_layer();
                        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
                        let id = d.insert(layer, 0, repeat)?;
                        sel.set([id]);
                        Ok(id.0)
                    })
                    .unwrap();
                let params = if command == "object.repeat.expand" { json!({}) } else { json!({"ids": [repeat], "textToOutlines": true}) };
                let made = run(&mut s, command, params);
                let mut kept_by = 0;
                s.doc().unwrap().doc.layers[0].walk(&mut |n| kept_by += usize::from(n.extras().wrap == Some(NEAR)));
                assert_eq!(kept_by, if kept { 9 } else { 0 }, "{command} {count}");
                assert_warns(&made, !kept, &format!("{command} {count}"));
            }
        }
    }

    /// Create Outlines warns once when the outlines of the type are past the limit.
    #[test]
    fn outlined_type_past_the_outline_limit_warns_once() {
        for (rows, kept) in [(1, true), (75, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let text = json!({"x": 0, "y": 20, "text": format!("{}\n", "word ".repeat(20)).repeat(rows), "size": 12});
            let ids = [(); 2].map(|()| run(&mut s, "text.create", text.clone())["id"].as_u64().unwrap());
            s.edit("Wrap", |d, sel| {
                for id in ids.map(NodeId) {
                    d.node_mut(id).unwrap().extras_mut().wrap = Some(NEAR);
                }
                sel.set(ids.map(NodeId));
                Ok(())
            })
            .unwrap();
            let made = run(&mut s, "type.createOutlines", json!({}));
            assert_eq!(top_wraps(&s), [kept.then_some(NEAR); 2], "{rows} rows");
            assert_warns(&made, !kept, &format!("{rows} rows"));
        }
    }

    /// Rasterize with a clipping mask warns when the mask, the outline of art with a Zig Zag effect, is
    /// past the limit.
    #[test]
    fn a_rasterized_clipping_mask_past_the_outline_limit_warns() {
        for (count, kept) in [(10, true), (2000, false)] {
            let (mut s, _) = wrapped(|d| {
                let mut n = filled(d, count);
                let params = json!({"size": 0.2, "ridges": 3, "points": "corner"});
                n.appearance.effects = vec![vectorcraft_doc::Effect { id: "distort.zigZag".into(), params, visible: true }];
                vec![n]
            });
            let made = run(&mut s, "object.rasterize", json!({"ppi": 72, "clippingMask": true}));
            assert_eq!(top_wraps(&s), [kept.then_some(NEAR)], "{count}");
            assert_warns(&made, !kept, &format!("{count}"));
        }
    }

    /// Losses count once however they nest, and do not count from a failed run or a copy.
    #[test]
    fn losses_count_from_the_runs_that_change_the_document() {
        let noted = |dropped| {
            move || {
                note_dropped(dropped);
                Ok(())
            }
        };
        let failed = || {
            note_dropped(true);
            Err::<(), _>(crate::EngineError::Other("undone".into()))
        };
        assert!(!with_dropped(noted(false)).unwrap().1);
        assert!(with_dropped(noted(true)).unwrap().1);
        assert!(with_dropped(|| with_dropped(noted(true))).unwrap().1, "the outer run has the loss of the inner one");
        let after_failure = with_dropped(|| {
            assert!(with_dropped(failed).is_err());
            Ok(())
        });
        assert!(!after_failure.unwrap().1);
        assert!(!with_dropped(|| on_copy(noted(true))).unwrap().1);

        let appended = format!("First; {WRAPS_DROPPED}");
        let prepended = format!("{WRAPS_DROPPED}; First");
        for (before, after, details) in [
            (json!({}), WRAPS_DROPPED, vec![WRAPS_DROPPED]),
            (json!({"warning": "First", "warningDetails": ["First"]}), appended.as_str(), vec!["First", WRAPS_DROPPED]),
            (json!({"warning": prepended, "warningDetails": [WRAPS_DROPPED, "First"]}), prepended.as_str(), vec![WRAPS_DROPPED, "First"]),
        ] {
            let mut reply = before.clone();
            warn_dropped(&mut reply, false);
            assert_eq!(reply, before);
            for _ in 0..2 {
                warn_dropped(&mut reply, true);
                assert_eq!(reply, json!({"warning": after, "warningDetails": details}));
            }
        }
    }

    /// The covered parts of a flattened wrap object count toward the limit of the outlines that type
    /// can join. Past it, the result has neither the options nor the covered parts, and the command
    /// warns.
    #[test]
    fn covered_parts_past_the_outline_limit_leave_a_flattened_wrap_object_without_its_text_wrap() {
        let near_in = TextWrap { offset: -2.0, invert: false };
        let inside = TextWrap { offset: 0.0, invert: true };
        for (wrap, tiles, kept) in [(near_in, 100_i32, true), (near_in, 200, false), (inside, 100, true), (inside, 200, false), (NEAR, 200, true)] {
            let (mut s, _) = page();
            let shown = rectangle(&mut s, [0, 250, 100, 50], "#336699", true, None);
            let mut ids = vec![shown];
            // Tiles 4 pt wide and high, 5 pt apart, in rows of 20 from (0, 100).
            s.edit("Add Tiles", |d, _| {
                let (parent, at, _) = d.position(NodeId(shown)).unwrap();
                let shape = d.node(NodeId(shown)).cloned().unwrap();
                for i in 0..tiles {
                    let (x, y) = (f64::from(i % 20) * 5.0, 100.0 + f64::from(i / 20) * 5.0);
                    let mut tile = shape.clone();
                    tile.id = d.alloc_id();
                    *tile.path_data_mut().unwrap() = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + 4.0, y + 4.0));
                    ids.push(tile.id.0);
                    d.insert(parent, at, tile)?;
                }
                Ok(())
            })
            .unwrap();
            run(&mut s, "select.set", json!({"ids": ids}));
            let wrapped = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
            run(&mut s, "object.textWrap.make", json!({"ids": [wrapped], "offset": wrap.offset, "invert": wrap.invert}));
            let cover = rectangle(&mut s, [0, 90, 150, 120], "#cc3300", false, None);
            let made = run(&mut s, "object.flattenTransparency", json!({"ids": [wrapped, cover]}));
            let flat = node(&s, made["ids"][0].as_u64().unwrap());
            let found: Vec<TextWrap> = wraps(&flat).into_iter().map(|(w, _)| w).collect();
            assert_eq!(found, kept.then_some(wrap).into_iter().collect::<Vec<_>>(), "{wrap:?} {tiles}");
            assert_eq!(unpainted(&flat), if kept { usize::try_from(tiles).unwrap() } else { 0 }, "{wrap:?} {tiles}");
            assert_warns(&made, !kept, &format!("{wrap:?} {tiles}"));
        }
    }
}
