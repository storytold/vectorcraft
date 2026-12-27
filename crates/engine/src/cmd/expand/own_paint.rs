//! What the steps of Object › Expand do about the fills and strokes that groups and layers have of
//! their own: `vectorcraft_flatten::own_paint` makes art of that paint where it reaches an object that a
//! step replaces, or tells which objects have to stay as they are.

use std::collections::HashSet;

use serde_json::{Value, json};
use vectorcraft_doc::live::MAX_GENERATED;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind};
pub(super) use vectorcraft_flatten::own_paint::{before_placed, is_placed};
use vectorcraft_flatten::own_paint::{
    PaintScope, collect_reaching_paint, is_replaced_live, kept_under, painted_roots, put_painted, repeats_sampled,
};

use super::super::brushsym::{expandable_instances, instances_fit, sampling_makes_art};
use super::super::edit::selected_roots;
use super::super::{EngineError, Result, Session};
use super::{Expandable, NOTHING_TO_EXPAND, append_warning};

/// The warning for objects that stay live, and Expand's error when nothing else changes.
pub(super) const LEFT_LIVE: &str = "Expand left some objects live because expanding them would change what a fill or stroke of a group around \
     them, or a 3D effect, draws";

/// The own fills and strokes of the groups under `roots` of `d` that Object turns into paths because they
/// reach an object that it expands.
pub(super) fn paint_to_art<'d>(d: &'d Document, roots: &[NodeId]) -> Vec<&'d AppearanceItem> {
    /// Adds the symbol instances whose copies a Repeat makes art of. `samples`: in a Repeat, whether one
    /// around `n` samples colors.
    fn add_sampled(n: &Node, samples: Option<bool>, out: &mut HashSet<NodeId>) {
        let samples = match &n.kind {
            NodeKind::Repeat(spec) => Some(samples == Some(true) || spec.samples_colors()),
            _ => samples,
        };
        if samples.is_some_and(|samples| sampling_makes_art(n, samples)) {
            out.insert(n.id);
        }
        for c in n.children().into_iter().flatten() {
            add_sampled(c, samples, out);
        }
    }
    let mut instances: HashSet<NodeId> = expandable_instances(d, roots).into_iter().collect();
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        add_sampled(n, None, &mut instances);
    }
    let replaced = |n: &Node| instances.contains(&n.id) || is_placed(n) || repeats_sampled(n);
    let mut out = vec![];
    for id in roots {
        if let Some(n) = d.node(*id) {
            collect_reaching_paint(n, PaintScope::of(d, *id), &replaced, &mut out);
        }
    }
    out
}

/// What a step of Expand replaces.
#[derive(Clone, Copy)]
pub(super) enum Step<'a> {
    PlacedDocuments,
    /// The symbol instances but those listed.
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
            Step::Instances(others) => expandable_instances(d, &roots).into_iter().filter(|id| !others.contains(id)).collect(),
            _ => HashSet::new(),
        };
        if !instances_fit(d, &instances) {
            // None of them expands, so nothing around them has to change.
            self.now = instances;
            return Ok(());
        }
        let replaced = |n: &Node| match step {
            Step::PlacedDocuments => is_placed(n),
            Step::Instances(_) => instances.contains(&n.id),
            // The placed documents left are those that stay, in copies too.
            Step::LiveObjects => is_placed(n) || repeats_sampled(n),
        };
        let painted = painted_roots(d, &roots, MAX_GENERATED, &replaced);
        if !painted.is_empty() {
            s.edit("Expand", |d, _| put_painted(d, painted))?;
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

/// List `left`, the objects that stayed live, in Expand's `reply`, with the reason.
pub(super) fn report_left(reply: &mut Value, left: &[NodeId]) {
    if left.is_empty() {
        return;
    }
    reply["leftLive"] = json!(left.iter().map(|id| id.0).collect::<Vec<_>>());
    // A reply with one warning can come without the list.
    if reply["warningDetails"].is_null()
        && let Some(warning) = reply["warning"].as_str()
    {
        reply["warningDetails"] = json!([warning]);
    }
    append_warning(reply, LEFT_LIVE);
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
