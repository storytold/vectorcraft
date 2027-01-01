//! What the steps of Object › Expand do about the fills and strokes that groups and layers have of
//! their own: `vectorcraft_flatten::own_paint` makes art of that paint where it reaches an object that a
//! step replaces, or tells which objects have to stay as they are.

use std::collections::HashSet;

use serde_json::{Value, json};
use vectorcraft_doc::live::max_generated;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind};
use vectorcraft_flatten::own_paint::{
    PaintScope, before_leaving, changes_shapes_in, collect_reaching_paint, is_replaced_live, kept_beside_art, kept_under, left_beside_art,
    linked_in_envelopes, painted_roots, put_painted, repeats_sampled, repeats_sampled_but,
};
pub(super) use vectorcraft_flatten::own_paint::{before_placed, is_placed};
use vectorcraft_flatten::repeats::repeats_in;

use super::super::brushsym::{InstanceClip, expandable_instances, instances_fit, instances_outside_envelopes, sampling_makes_art};
use super::super::edit::selected_roots;
use super::super::faces::Unexpanded;
use super::super::live::reshaped_envelopes_under;
use super::super::pathops::outlinable;
use super::super::textwrap_results::fit_made_wraps;
use super::super::typecmd::{outlined_on_plane_first, outlines_change_group_paint};
use super::super::{EngineError, Result, Session};
use super::{Expandable, NOTHING_TO_EXPAND, append_warning};

/// The warning for objects that stay live, and Expand's error when nothing else changes.
pub(super) const LEFT_LIVE: &str = "Expand left some objects live because expanding them would change what a fill or stroke of a group around \
     them, or a 3D effect, draws";

/// The symbol instances under `roots` of `d` that stay linked in the copies of Repeats, because an envelope that
/// Expand does not expand is around `roots`.
fn linked_under(d: &Document, roots: &[NodeId]) -> HashSet<NodeId> {
    roots.iter().filter_map(|id| d.node(*id)).flat_map(|n| linked_in_envelopes(n, InstanceClip::of(d, n.id), true)).collect()
}

/// The own fills and strokes of the groups under `roots` of `d` that Object turns into paths because they
/// reach an object that it expands.
pub(super) fn paint_to_art<'d>(d: &'d Document, roots: &[NodeId]) -> Vec<&'d AppearanceItem> {
    /// What is around an object that `add_replaced` visits.
    #[derive(Clone, Copy)]
    struct Around {
        scope: PaintScope,
        /// Whether a Repeat around it samples colors; `None` without a Repeat.
        samples: Option<bool>,
        /// Whether a selected envelope holds it. The envelope expands as a whole, with its type as outlines.
        envelope: bool,
    }

    /// Adds sampled symbol instances but those in `linked`, and type whose outlines add shapes to group paint.
    fn add_replaced(d: &Document, n: &Node, around: Around, linked: &HashSet<NodeId>, out: &mut HashSet<NodeId>) {
        let Around { scope, samples, envelope } = around;
        let samples = match &n.kind {
            NodeKind::Repeat(spec) => Some(samples == Some(true) || spec.samples_colors()),
            _ => samples,
        };
        let outlined = matches!(n.kind, NodeKind::Text(_)) && scope.is_painted() && (!envelope || outlined_on_plane_first(d, n));
        let sampled = samples.is_some_and(|samples| sampling_makes_art(n, samples)) && !linked.contains(&n.id);
        if sampled || (outlined && outlines_change_group_paint(d, n)) {
            out.insert(n.id);
        }
        let envelope = envelope || matches!(n.kind, NodeKind::Envelope { .. });
        let clip_at = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            add_replaced(d, c, Around { scope: scope.member(n, clip_at == Some(i)), samples, envelope }, linked, out);
        }
    }
    let linked = linked_under(d, roots);
    let mut replaced_ids: HashSet<NodeId> = expandable_instances(d, roots).into_iter().collect();
    replaced_ids.extend(reshaped_envelopes_under(d, roots));
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        add_replaced(d, n, Around { scope: PaintScope::of(d, n.id), samples: None, envelope: false }, &linked, &mut replaced_ids);
    }
    let replaced = |n: &Node| replaced_ids.contains(&n.id) || is_placed(n) || repeats_sampled_but(n, &linked);
    let mut out = vec![];
    for id in roots {
        if let Some(n) = d.node(*id) {
            collect_reaching_paint(n, PaintScope::of(d, *id), &replaced, &mut out);
        }
    }
    out
}

/// The symbol instances, placed documents and other live objects under `roots` of `d` that Object leaves as they
/// are ([`Kept`]). Those in an object with a visible effect are left out: Expand Appearance makes art of that
/// object with what it holds.
pub(super) fn left_as_they_are(d: &Document, roots: &[NodeId]) -> HashSet<NodeId> {
    fn leave_out(n: &Node, baked: bool, kept: &mut HashSet<NodeId>) {
        let baked = baked || n.appearance.effects.iter().any(|e| e.visible);
        if baked {
            kept.remove(&n.id);
        }
        for c in n.children().into_iter().flatten() {
            leave_out(c, baked, kept);
        }
    }
    let instances: HashSet<NodeId> = expandable_instances(d, roots).into_iter().collect();
    let replaced = |n: &Node| instances.contains(&n.id) || is_placed(n) || repeats_sampled(n);
    let mut kept = kept_beside_art(d, roots, &replaced);
    if !kept.is_empty() {
        for n in roots.iter().filter_map(|id| d.node(*id)) {
            leave_out(n, false, &mut kept);
        }
    }
    kept
}

/// The objects under some roots that the own fills and strokes of a group or layer around them paint, and that
/// Expand can give other shapes.
#[derive(Default)]
struct Painted {
    /// The outermost envelopes.
    envelopes: Vec<NodeId>,
    /// The type outside envelopes, which expand with their type as outlines.
    types: Vec<NodeId>,
    /// The paths, compound shapes and type with strokes to outline.
    stroked: Vec<NodeId>,
}

impl Painted {
    /// Adds those in `n`, which has `scope`. An object with a visible effect is left out with what it holds, as in
    /// [`left_as_they_are`].
    fn add(&mut self, n: &Node, scope: PaintScope, in_envelope: bool) {
        if n.appearance.effects.iter().any(|e| e.visible) {
            return;
        }
        let envelope = matches!(n.kind, NodeKind::Envelope { .. });
        if scope.is_painted() {
            let own_stroke = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st)));
            let stroked = match &n.kind {
                NodeKind::Text(t) => own_stroke || t.runs.iter().any(|run| run.style.has_stroke()),
                NodeKind::Path { .. } | NodeKind::Compound { .. } => own_stroke,
                _ => own_stroke && n.is_compound_shape(),
            };
            self.stroked.extend(stroked.then_some(n.id));
            self.types.extend((!in_envelope && matches!(n.kind, NodeKind::Text(_))).then_some(n.id));
            self.envelopes.extend((!in_envelope && envelope).then_some(n.id));
        }
        // The members of a compound path have no strokes of their own to outline.
        if matches!(n.kind, NodeKind::Compound { .. }) {
            return;
        }
        let clip_at = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            self.add(c, scope.member(n, clip_at == Some(i)), in_envelope || envelope);
        }
    }
}

/// Adds to `stays` the envelopes, with what they hold, the type and the strokes under `roots` of `d` that Expand
/// leaves because the own fills and strokes of a group around them stay ([`left_beside_art`]). A shape is
/// evaluated only where that paint reaches it.
pub(super) fn leave_painted(d: &Document, roots: &[NodeId], stays: &mut Unexpanded) {
    let mut painted = Painted::default();
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        painted.add(n, PaintScope::of(d, n.id), false);
    }
    let reached: Vec<NodeId> = left_beside_art(d, &painted.envelopes).into_iter().collect();
    for n in reshaped_envelopes_under(d, &reached).iter().filter_map(|id| d.node(*id)) {
        n.walk(&mut |c| {
            stays.whole.insert(c.id);
            stays.live.insert(c.id);
        });
    }
    for n in left_beside_art(d, &painted.types).iter().filter_map(|id| d.node(*id)) {
        if outlines_change_group_paint(d, n) {
            stays.whole.insert(n.id);
        }
    }
    for n in left_beside_art(d, &painted.stroked).iter().filter_map(|id| d.node(*id)) {
        stays.strokes.insert(n.id);
        // The fills of a compound shape expand once its strokes are outlined, which makes it a path.
        if n.is_compound_shape() {
            stays.fills.insert(n.id);
        }
    }
}

/// The Repeats in the envelopes under `roots` of `d` whose copies can become art of symbol instances, with the
/// Repeats in them. They expand with the envelope, which maps its contents from bounds that have an instance as
/// a square of a fixed size. Instances in a clipping path stay linked, so the Repeats there are left out.
pub(super) fn sampled_repeats_in_envelopes(d: &Document, roots: &[NodeId]) -> HashSet<NodeId> {
    fn collect(d: &Document, n: &Node, enveloped: bool, out: &mut HashSet<NodeId>) {
        if enveloped && repeats_sampled(n) && !InstanceClip::of(d, n.id).adds_nothing {
            out.extend(repeats_in(n));
            return;
        }
        let enveloped = enveloped || matches!(n.kind, NodeKind::Envelope { .. });
        for c in n.children().into_iter().flatten() {
            collect(d, c, enveloped, out);
        }
    }
    let mut out = HashSet::new();
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        collect(d, n, false, &mut out);
    }
    out
}

/// What a step of Expand replaces.
#[derive(Clone, Copy)]
pub(super) enum Step<'a> {
    PlacedDocuments,
    /// The symbol instances outside envelopes but those listed.
    Instances(&'a HashSet<NodeId>),
    /// Intertwine groups, blends and Repeats.
    LiveObjects,
}

/// The objects that Object › Expand leaves as they are to keep the look of the art.
pub(super) struct Kept {
    /// Off for Copy, which refuses such objects.
    on: bool,
    /// Those that the next step leaves.
    pub(super) now: HashSet<NodeId>,
    /// Those that any step so far left.
    ever: HashSet<NodeId>,
}

impl Kept {
    pub(super) fn new(on: bool) -> Self {
        Self { on, now: HashSet::new(), ever: HashSet::new() }
    }

    /// Those that the next step leaves; `None` when Expand refuses them.
    pub(super) fn listed(&self) -> Option<&HashSet<NodeId>> {
        self.on.then_some(&self.now)
    }

    /// Note the objects that a step left as they are.
    pub(super) fn note(&mut self, kept: &HashSet<NodeId>) {
        self.ever.extend(kept);
    }

    /// Prepare the selection for `step`: groups whose paint reaches what it replaces get that paint as
    /// art, and [`Self::now`] lists what stays. `e`, what the selection holds, follows.
    pub(super) fn before(&mut self, s: &mut Session, step: Step<'_>, e: &mut Expandable) -> Result<()> {
        if !self.on {
            return Ok(());
        }
        let roots = selected_roots(s)?;
        let d = &s.doc()?.doc;
        let instances: HashSet<NodeId> = match step {
            Step::Instances(others) => instances_outside_envelopes(d, &roots).into_iter().filter(|id| !others.contains(id)).collect(),
            _ => HashSet::new(),
        };
        if !instances_fit(d, &instances) {
            // None of them expands, so nothing around them has to change.
            self.now = instances;
            return Ok(());
        }
        let linked = linked_under(d, &roots);
        let replaced = |n: &Node| match step {
            Step::PlacedDocuments => is_placed(n),
            Step::Instances(_) => instances.contains(&n.id),
            // The placed documents left are those that stay, in copies too.
            Step::LiveObjects => is_placed(n) || repeats_sampled_but(n, &linked),
        };
        let painted = painted_roots(d, &roots, max_generated(), &replaced);
        if !painted.is_empty() {
            s.edit("Expand", |d, _| {
                let before = d.clone();
                let ids: Vec<NodeId> = painted.iter().map(|(id, _)| *id).collect();
                put_painted(d, painted)?;
                fit_made_wraps(&before, d, ids)
            })?;
            // The art has strokes and fills to expand.
            let (placed, symbols) = (e.placed, e.symbols);
            *e = Expandable::of(&s.doc()?.doc, &roots);
            (e.placed, e.symbols) = (placed, symbols);
        }
        let d = &s.doc()?.doc;
        self.now = kept_under(d, &roots, &replaced);
        if !self.now.is_empty() {
            e.leave(d, &roots, &self.now);
            self.ever.extend(&self.now);
        }
        Ok(())
    }

    /// Whether a blend of `roots` that expands holds an object that stays, or an Intertwine group. Steps
    /// between a path and a group pair the path with the group's members, and those between a path and an
    /// Intertwine group do not. So the blend becomes its steps before the objects in its keys expand.
    pub(super) fn in_blend_keys(&self, d: &Document, roots: &[NodeId]) -> bool {
        let mut found = false;
        for blend in roots.iter().filter_map(|id| d.node(*id)) {
            blend.walk(&mut |n| {
                if self.on && !found && matches!(n.kind, NodeKind::Blend { .. }) && !self.now.contains(&n.id) {
                    n.walk(&mut |c| found |= self.now.contains(&c.id) || matches!(c.kind, NodeKind::Intertwine { .. }));
                }
            });
        }
        found
    }

    /// The objects in the selection that a step left as they are and that are still live.
    pub(super) fn left(&self, s: &Session) -> Result<Vec<NodeId>> {
        let mut left = vec![];
        if !self.ever.is_empty() {
            let d = &s.doc()?.doc;
            for n in selected_roots(s)?.iter().filter_map(|id| d.node(*id)) {
                n.walk(&mut |c| {
                    if self.ever.contains(&c.id) && (is_replaced_live(c) || matches!(c.kind, NodeKind::SymbolInstance { .. })) {
                        left.push(c.id);
                    }
                });
            }
        }
        Ok(left)
    }
}

/// Expand's `error` when no step changed anything, or why `left` stayed live when that is the reason.
pub(super) fn no_change_error(error: EngineError, left: &[NodeId]) -> EngineError {
    match &error {
        EngineError::Other(message) if !left.is_empty() && message == NOTHING_TO_EXPAND => EngineError::Other(LEFT_LIVE.into()),
        _ => error,
    }
}

/// The warning of the other commands for objects that they left as they are, and their error when they
/// left them all.
pub(in crate::cmd) const LEFT_AS_THEY_ARE: &str = "Some objects were left as they are because replacing them would change what a fill or stroke of a group \
     around them draws (expand the appearance of that group first)";

/// Prepare `d` for replacing the symbol instances `ids` with their art
/// ([`before_leaving`]), take those that have to stay out of `ids`, and return them. An error when no other
/// instance can be replaced, as one of a symbol that `d` lacks can't.
pub(in crate::cmd) fn before_breaking(d: &mut Document, ids: &mut Vec<NodeId>) -> Result<Vec<NodeId>> {
    let names: HashSet<&str> = d.symbols.iter().map(|sym| sym.name.as_str()).collect();
    let held = |n: &Node| matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if names.contains(symbol.as_str()));
    let replaced: Vec<NodeId> = ids.iter().copied().filter(|id| d.node(*id).is_some_and(held)).collect();
    let kept = before_leaving(d, &replaced, max_generated())?;
    let (rest, left) = without_kept(ids, &replaced, &kept)?;
    *ids = rest;
    Ok(left)
}

/// The objects `ids` without those in `kept`, and those. An error when `kept` holds all of `replaced`, the ones of
/// `ids` that the command can replace.
fn without_kept(ids: &[NodeId], replaced: &[NodeId], kept: &HashSet<NodeId>) -> Result<(Vec<NodeId>, Vec<NodeId>)> {
    if !kept.is_empty() && replaced.iter().all(|id| kept.contains(id)) {
        return Err(EngineError::Other(LEFT_AS_THEY_ARE.into()));
    }
    Ok(ids.iter().partition(|id| !kept.contains(*id)))
}

/// [`before_breaking`] for the live objects `ids`, which become groups: returns those to expand, and those that
/// have to stay. Only the ones that draw other shapes as a group ([`changes_shapes_in`]) count.
pub(in crate::cmd) fn before_expanding(d: &mut Document, ids: &[NodeId]) -> Result<(Vec<NodeId>, Vec<NodeId>)> {
    let changed: Vec<NodeId> = ids.iter().copied().filter(|id| changes_shapes_in(d, *id)).collect();
    before_changing(d, ids, &changed)
}

/// [`before_expanding`] for any objects `ids`, of which the command gives those in `changed` other shapes.
pub(in crate::cmd) fn before_changing(d: &mut Document, ids: &[NodeId], changed: &[NodeId]) -> Result<(Vec<NodeId>, Vec<NodeId>)> {
    let kept = before_leaving(d, changed, max_generated())?;
    without_kept(ids, ids, &kept)
}

/// List `left`, the objects that stayed live, in Expand's `reply`, with the reason.
pub(super) fn report_left(reply: &mut Value, left: &[NodeId]) {
    report_left_because(reply, left, LEFT_LIVE);
}

/// List `left`, the objects that a command left as they are, in its `reply`, after those listed there for another
/// reason, with `reason` as the warning.
pub(in crate::cmd) fn report_left_because(reply: &mut Value, left: &[NodeId], reason: &str) {
    if left.is_empty() {
        return;
    }
    let mut listed = reply["leftLive"].as_array().cloned().unwrap_or_default();
    listed.extend(left.iter().map(|id| json!(id.0)));
    reply["leftLive"] = Value::Array(listed);
    // A reply with one warning can come without the list.
    if reply["warningDetails"].is_null()
        && let Some(warning) = reply["warning"].as_str()
    {
        reply["warningDetails"] = json!([warning]);
    }
    append_warning(reply, reason);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::live::EnvelopeKind;
    use vectorcraft_doc::{Appearance, RepeatSpec};

    use super::*;

    /// A sampled Repeat in an envelope is left to it with the Repeats in it, and not when the envelope is a
    /// clipping path.
    #[test]
    fn sampled_repeats_are_left_to_an_envelope_that_is_no_clipping_path() {
        let mut dot = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
        dot.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
        let repeat = |id, source| Arc::new(Node::new(NodeId(id), NodeKind::Repeat(RepeatSpec::mirror(vec![source], 90.0, 5.0))));
        let content = vec![repeat(3, repeat(2, Arc::new(dot)))];
        let kind = Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 0 });
        let envelope = NodeKind::Envelope { content, kind, fidelity: 50.0, editing: false, options: Default::default(), frame: Default::default() };
        let square = Node::path(NodeId(5), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        for (clips, left) in [(false, HashSet::from([NodeId(2), NodeId(3)])), (true, HashSet::new())] {
            let mut group = Node::group(NodeId(6), vec![Arc::new(Node::new(NodeId(4), envelope.clone())), Arc::new(square.clone())]);
            group.set_clips(clips);
            let mut d = Document::new(100.0, 100.0);
            d.raise_next_id(100);
            let group = d.insert(d.default_layer(), 0, group).unwrap();
            assert_eq!(sampled_repeats_in_envelopes(&d, &[group]), left, "clips: {clips}");
        }
    }

    #[test]
    fn left_live_extends_the_separate_warnings() {
        let mut reply = json!({"warning": "First; Second", "warningDetails": ["First", "Second"]});
        report_left(&mut reply, &[NodeId(7)]);
        assert_eq!(reply["leftLive"], json!([7]));
        assert_eq!(reply["warning"], json!(format!("First; Second; {LEFT_LIVE}")));
        assert_eq!(reply["warningDetails"], json!(["First", "Second", LEFT_LIVE]));

        let mut reply = json!({"warning": "One warning; with punctuation"});
        report_left(&mut reply, &[NodeId(7)]);
        assert_eq!(reply["warningDetails"], json!(["One warning; with punctuation", LEFT_LIVE]));
        report_left_because(&mut reply, &[NodeId(9)], "Another reason");
        assert_eq!(reply["leftLive"], json!([7, 9]));
        assert_eq!(reply["warningDetails"], json!(["One warning; with punctuation", LEFT_LIVE, "Another reason"]));
    }
}
