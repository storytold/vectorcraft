//! The offsets that a preview of the Offset Path effect draws, made ahead of it away from the session.
//!
//! Drawing an Offset Path effect reads its results from a store that all threads share (`vectorcraft-effects`,
//! `offset/kept.rs`). [`OffsetRun`] fills that store on threads of its own, so that the preview then draws without
//! making them. It changes no document: an offset it did not make, or that the store let go of, is made when the preview
//! draws.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Map, Value};
use vectorcraft_doc::cancel::CancelToken;
use vectorcraft_doc::{Document, Effect, Node, NodeId, NodeKind, Selection};
use vectorcraft_render::effects;
use vectorcraft_render::effects::stroke::{trims_inner_lobes, with_trim_inner_lobes};
use vectorcraft_text::FontWait;

use super::{EffectTarget, effect_targets, index_param, item_target, set_params_effects};
use crate::Session;
use crate::file_access::ScopeHandle;

/// The effect that this preview prepares.
const EFFECT: &str = "path.offsetPath";

/// The most threads that make offsets at once.
const MAX_THREADS: usize = 8;

/// What the command does to the effects of each target.
#[derive(Clone)]
enum Change {
    /// `effect.apply` adds this effect after the others.
    Add(Effect),
    /// `effect.setParams` gives the effect at the target's index these values.
    Set(Map<String, Value>),
}

/// The offsets of one preview: the command and its params, and the art they were prepared for.
#[derive(Clone)]
pub struct OffsetRun {
    /// The command the preview will run.
    command: String,
    /// The parameters the preview will use.
    params: Value,
    /// The document the preview starts from.
    doc: Arc<Document>,
    /// The selection and active row the preview starts from.
    aim: Aim,
    /// The objects and appearance items the command edits.
    targets: Vec<EffectTarget>,
    /// The edit to apply to each target before measurement.
    change: Change,
    /// The settings to carry to the workers.
    around: Around,
    /// Keeps the store large enough for the offsets of many objects while the run, or its result, is held.
    _room: Arc<effects::OffsetRoom>,
}

/// What a thread has in effect that the threads working for it need too.
#[derive(Clone)]
pub(crate) struct Around {
    /// The file access scope.
    files: ScopeHandle,
    /// The font loading policy.
    fonts: FontWait,
    /// Whether stroke offsets trim inner lobes.
    trim: bool,
}

impl Around {
    /// Captures the settings of the current thread.
    pub(crate) fn current() -> Self {
        Self { files: ScopeHandle::capture(), fonts: FontWait::current(), trim: trims_inner_lobes() }
    }

    /// Runs `f` with the captured settings on this thread.
    pub(crate) fn run(self, f: impl FnOnce()) {
        let Self { files, fonts, trim } = self;
        files.run(|| fonts.run(|| with_trim_inner_lobes(trim, f)));
    }
}

/// What a command without `ids` or `item` edits.
#[derive(Clone, PartialEq)]
struct Aim {
    /// The selected objects.
    selected: Vec<NodeId>,
    /// The object, group or layer targeted in the Layers panel.
    layer_target: Option<NodeId>,
    /// The Appearance panel's active row.
    item: Option<usize>,
}

impl Aim {
    /// Records the selection and active appearance row.
    fn of(s: &Session, selection: &Selection) -> Self {
        Self { selected: selection.objects.clone(), layer_target: selection.target, item: s.appearance_item() }
    }

    /// Do the selection and active appearance row match this aim?
    fn is(&self, s: &Session, selection: &Selection) -> bool {
        self.selected == selection.objects && self.layer_target == selection.target && self.item == s.appearance_item()
    }
}

impl PartialEq for OffsetRun {
    /// Compares the document snapshot, aim, command, and parameters.
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.doc, &other.doc) && self.aim == other.aim && self.command == other.command && self.params == other.params
    }
}

/// The art and the selection a preview in the active document starts from: those of the interaction in progress, or
/// the document's own.
fn baseline(s: &Session) -> Option<(&Arc<Document>, &Selection)> {
    let st = s.active()?;
    Some(st.interaction.as_ref().map_or((&st.doc, &st.selection), |it| (&it.doc, &*it.selection)))
}

/// Runs `f` with the active document and its selection as the next preview starts from them ([`baseline`]), then puts
/// back what shows: the preview on show can make two effects of an object equal, or tell two apart, and an aligned edit
/// finds its effects by comparing them.
fn at_baseline<T>(s: &mut Session, f: impl FnOnce(&Session) -> T) -> T {
    let start = baseline(s).map(|(doc, selection)| (doc.clone(), selection.clone()));
    let shown = start
        .zip(s.active_mut())
        .map(|((doc, selection), st)| (std::mem::replace(&mut st.doc, doc), std::mem::replace(&mut st.selection, selection)));
    let found = f(s);
    if let Some(((doc, selection), st)) = shown.zip(s.active_mut()) {
        st.doc = doc;
        st.selection = selection;
    }
    found
}

impl OffsetRun {
    /// The stack of a thread that makes offsets: groups nest, and each level is measured by a call of its own.
    pub const STACK: usize = 16 << 20;

    /// Would [`OffsetRun::prepare`] with `command` and `p` give this run again? Found without looking for the targets in
    /// the document, for a check on every frame.
    pub fn is_for(&self, s: &Session, command: &str, p: &Value) -> bool {
        self.command == command
            && self.params == *p
            && baseline(s).is_some_and(|(doc, selection)| Arc::ptr_eq(doc, &self.doc) && self.aim.is(s, selection))
    }

    /// What a preview of `command` (`effect.apply` or `effect.setParams`) with params `p` offsets in the active document.
    /// For `effect.apply`, the `effect` key names the effect.
    /// `None` when it changes another effect or when the command refuses `p` or has no targets.
    pub fn prepare(s: &mut Session, command: &str, p: &Value) -> Option<Self> {
        // Asked first, so that the document stays as it is for every other effect.
        let offsets = command == "effect.setParams" || (command == "effect.apply" && p["effect"] == EFFECT);
        offsets.then(|| at_baseline(s, |s| Self::prepare_here(s, command, p))).flatten()
    }

    /// [`OffsetRun::prepare`] in the document as it is.
    fn prepare_here(s: &Session, command: &str, p: &Value) -> Option<Self> {
        let index = if command == "effect.setParams" { Some(index_param(p, "index", command).ok()?) } else { None };
        if index.is_some() {
            let edited = set_params_effects(s, p);
            if edited.is_empty() || edited.iter().any(|id| id != EFFECT) || p.get("visible").is_some() {
                return None;
            }
        }
        s.check_params(command, p).ok()?;
        let given = p.get("params").cloned().unwrap_or(Value::Null);
        let change = match (index, given) {
            (None, given @ (Value::Object(_) | Value::Null)) => Change::Add(effects::new_effect(EFFECT, &given)?),
            (Some(_), Value::Object(given)) => Change::Set(given),
            _ => return None,
        };
        let targets = effect_targets(s, p, item_target(s, p, command).ok()?, index, command).ok()?;
        let st = s.active()?;
        if targets.is_empty() {
            return None;
        }
        let (doc, aim) = (st.doc.clone(), Aim::of(s, &st.selection));
        let (around, room) = (Around::current(), Arc::new(effects::OffsetRoom::take()));
        Some(Self { command: command.into(), params: p.clone(), doc, aim, targets, change, around, _room: room })
    }

    /// Makes the offsets until `token` is canceled and returns the number of targets completed.
    /// Makes no offsets and returns 0 when the document draws plug-in effects, which run on the thread that draws them.
    /// Checks for cancellation between children during traversal and between objects during measurement.
    /// Workers offset the members of a group or layer one by one before measuring the whole target.
    /// Call it on a thread with a stack of [`OffsetRun::STACK`].
    pub fn run(&self, token: &CancelToken) -> usize {
        if vectorcraft_render::draws_plugin_effects(&self.doc) {
            return 0;
        }
        // An effect of a group's fill or stroke does not offset its members.
        let own = self.targets.iter().filter(|(_, item, _)| item.is_none()).take_while(|_| !token.is_cancelled());
        let members: Vec<_> = own.filter_map(|target| self.changed(target)).flat_map(|node| members_of(node, token)).collect();
        self.measure_each(token, members.len(), |i| members.get(i)?.grouped());
        self.measure_each(token, self.targets.len(), |i| self.changed(self.targets.get(i)?).map(Arc::new))
    }

    /// Measures the objects that `object` gives for indices below `count` until `token` is canceled.
    /// Returns the number of objects measured.
    fn measure_each(&self, token: &CancelToken, count: usize, object: impl Fn(usize) -> Option<Arc<Node>> + Sync) -> usize {
        let threads = vectorcraft_render::usable_threads().min(MAX_THREADS).min(count);
        let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let work = || {
            let symbols = self.doc.symbol_boxes();
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= count || token.is_cancelled() {
                    break;
                }
                // The preview meets the same panic, and reports it, when it draws the object.
                let measured = crate::guard::catch_panic(|| {
                    let node = object(i)?;
                    vectorcraft_render::effect_bounds(&symbols, &node);
                    // The effects of a fill or stroke run when it is painted.
                    (!token.is_cancelled()).then(|| vectorcraft_render::drawn_bounds_with(&symbols, &node))
                });
                if matches!(measured, Ok(Some(_))) {
                    done.fetch_add(1, Ordering::Relaxed);
                }
            }
        };
        std::thread::scope(|scope| {
            for _ in 0..threads {
                let around = self.around.clone();
                let thread = std::thread::Builder::new().name("vectorcraft-offsets".into()).stack_size(Self::STACK);
                // Where no more threads start, the ones that did make the rest.
                if thread.spawn_scoped(scope, move || around.run(work)).is_err() {
                    break;
                }
            }
        });
        done.into_inner()
    }

    /// The object of `target` as the command leaves it.
    fn changed(&self, &(id, at, index): &EffectTarget) -> Option<Node> {
        let mut node = self.doc.node(id)?.clone();
        let list = node.appearance.effects_mut(at)?;
        match &self.change {
            Change::Add(effect) => list.push(effect.clone()),
            Change::Set(given) => {
                let effect = list.get_mut(index)?;
                if !effect.params.is_object() {
                    effect.params = effects::merged_params(EFFECT, &Value::Null);
                }
                effect.params.as_object_mut()?.extend(given.clone());
            }
        }
        Some(node)
    }
}

/// An emptied group or layer shared by all the members it contains.
struct Chain {
    /// The group or layer with its appearance and other properties intact.
    empty: Node,
    /// The next enclosing group or layer, if any.
    above: Option<Arc<Chain>>,
}

/// An object to measure on its own inside its enclosing groups or layers.
struct Member {
    /// The object to keep whole during measurement.
    leaf: Arc<Node>,
    /// The immediate parent of the object.
    chain: Arc<Chain>,
}

impl Member {
    /// Builds this member's tree for one measurement, starting at the leaf and ending at the target.
    fn grouped(&self) -> Option<Arc<Node>> {
        let mut node = self.leaf.clone();
        let mut parent = Some(self.chain.as_ref());
        while let Some(chain) = parent {
            let mut group = chain.empty.clone();
            group.children_mut()?.push(node);
            node = Arc::new(group);
            parent = chain.above.as_deref();
        }
        Some(node)
    }
}

/// Collects the members of an eligible group or layer until canceled. Other targets give no members.
fn members_of(node: Node, token: &CancelToken) -> Vec<Member> {
    let mut members = Vec::new();
    if !token.is_cancelled() && holds_members(&node) {
        each_alone(&node, None, token, &mut members);
    }
    members
}

/// Is `node` a group or layer that draws its members separately, clips nothing, and has no effect of its own but Offset Path?
fn holds_members(node: &Node) -> bool {
    let offset_alone = || node.appearance.effects.iter().all(|e| !e.visible || e.id == EFFECT);
    matches!(node.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && !node.clips() && !effects::combines_members(node) && offset_alone()
}

/// Records the descendants of an eligible group or layer with a shared copy of their enclosing groups.
fn each_alone(node: &Node, above: Option<Arc<Chain>>, token: &CancelToken, members: &mut Vec<Member>) {
    let Some(children) = node.children() else { return };
    let mut empty = node.clone();
    if let Some(children) = empty.children_mut() {
        *children = Vec::new();
    }
    let chain = Arc::new(Chain { empty, above });
    for child in children {
        if token.is_cancelled() {
            break;
        }
        if holds_members(child) {
            each_alone(child, Some(chain.clone()), token, members);
        } else {
            members.push(Member { leaf: child.clone(), chain: chain.clone() });
        }
    }
}

/// Tests for Offset Path preview preparation and member measurement.
#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Creates a test rectangle at the given horizontal position.
    fn rect(s: &mut Session, x: u32) -> NodeId {
        NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap())
    }

    /// Applies Offset Path to a test object.
    fn offset(s: &mut Session, id: NodeId, offset: u32) {
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": EFFECT, "item": null, "params": {"offset": offset}})).unwrap();
    }

    /// The preview on show makes the two effects of the second object equal. The next values still go to the one that is
    /// the first object's, and the preview stays on show.
    #[test]
    fn targets_are_found_in_the_art_a_preview_starts_from() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let (first, second) = (rect(&mut s, 10), rect(&mut s, 90));
        offset(&mut s, first, 10);
        offset(&mut s, second, 20);
        offset(&mut s, second, 10);
        s.execute("select.set", &json!({"ids": [first.0, second.0]})).unwrap();
        let start = s.doc().unwrap().doc.clone();
        let edit = |offset: u32| json!({"index": 0, "item": null, "aligned": true, "params": {"offset": offset}});
        s.begin_interaction("Offset Path").unwrap();
        s.preview("effect.setParams", &edit(20)).unwrap();
        let (shown, selection) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().selection.clone());

        let run = OffsetRun::prepare(&mut s, "effect.setParams", &edit(30)).unwrap();
        assert_eq!(run.targets, [(first, None, 0), (second, None, 1)]);
        assert_eq!(*run.doc, *start);
        let changed = run.changed(&run.targets[1]).unwrap();
        assert_eq!([0, 1].map(|i| changed.appearance.effects[i].params["offset"].as_f64()), [Some(20.0), Some(30.0)]);
        let st = s.doc().unwrap();
        assert!(Arc::ptr_eq(&st.doc, &shown) && st.selection == selection);
    }

    /// The members of a group are offset one by one, in the groups they are in. Clip groups, Shaper groups, and groups
    /// with another effect stay whole. A canceled traversal collects no members.
    #[test]
    fn a_group_is_offset_a_member_at_a_time() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let rects = [10, 90, 170, 250, 330, 410, 490].map(|x| rect(&mut s, x).0);
        let group = |s: &mut Session, ids: &[u64]| s.execute("object.group", &json!({"ids": ids})).unwrap()["id"].as_u64().unwrap();
        let inner = group(&mut s, &rects[1..3]);
        let clipped = group(&mut s, &rects[3..5]);
        let shaper = group(&mut s, &rects[5..]);
        let outer = group(&mut s, &[rects[0], inner, clipped, shaper]);
        let doc = Arc::make_mut(&mut s.active_mut().unwrap().doc);
        let NodeKind::Group { clip, .. } = &mut doc.node_mut(NodeId(clipped)).unwrap().kind else { panic!("a group") };
        *clip = true;
        doc.node_mut(NodeId(shaper)).unwrap().extras_mut().shaper = Some(Box::default());
        let node = doc.node(NodeId(outer)).unwrap().clone();

        let leaves = |n: &Node| {
            let mut leaves = vec![];
            n.walk(&mut |n| leaves.extend(n.children().is_none().then_some(n.id.0)));
            leaves
        };
        let token = CancelToken::new();
        let members = members_of(node.clone(), &token);
        let alone: Vec<_> = members.iter().map(|m| leaves(&m.grouped().unwrap())).collect();
        assert_eq!(alone, [vec![rects[0]], vec![rects[1]], vec![rects[2]], vec![rects[3], rects[4]], vec![rects[5], rects[6]]]);
        assert!(members_of(doc.node(NodeId(shaper)).unwrap().clone(), &token).is_empty());
        assert!(Arc::ptr_eq(&members[1].chain, &members[2].chain));
        assert!(Arc::ptr_eq(&members[0].chain, members[1].chain.above.as_ref().unwrap()));

        let mut twisted = node.clone();
        twisted.appearance.effects.push(effects::new_effect("distort.twist", &Value::Null).unwrap());
        assert!(members_of(twisted, &token).is_empty());
        assert!(members_of(doc.node(NodeId(rects[0])).unwrap().clone(), &token).is_empty());

        let canceled = CancelToken::new();
        canceled.cancel();
        assert!(members_of(node, &canceled).is_empty());

        s.execute("select.set", &json!({"ids": [outer]})).unwrap();
        let run = OffsetRun::prepare(&mut s, "effect.apply", &json!({"effect": EFFECT, "item": null})).unwrap();
        assert_eq!(run.run(&token), 1);
    }

    /// A run is not for the same values once another row, or a layer, is what the command edits.
    #[test]
    fn a_run_is_for_the_row_and_layer_it_was_prepared_for() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        rect(&mut s, 10);
        let layer = s.doc().unwrap().doc.layers[0].id;
        let p = json!({"effect": EFFECT, "params": {"offset": 4}});
        for (command, params) in
            [("appearance.setActiveItem", json!({"index": 1})), ("layer.target", json!({"id": layer.0, "preserveSelection": true}))]
        {
            let run = OffsetRun::prepare(&mut s, "effect.apply", &p).unwrap();
            assert!(run.is_for(&s, "effect.apply", &p));
            s.execute(command, &params).unwrap();
            assert!(!run.is_for(&s, "effect.apply", &p), "{command}");
        }
    }
}
