use std::borrow::Cow;
use std::collections::HashSet;

use vectorcraft_doc::Selection;
use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, trims_inner_lobes, with_lobe_fallback, with_trim_inner_lobes};

use super::analysis::painted;
use super::apply::{
    LeftArt, Plan, apply_with_repeat_placement, flattened_clip_layers, group_clip_layers, group_flattened_layers, needs_selected_repeat_placement,
    opaque, place_selected_repeat_sources, plan, plan_placed_sources, stroked,
};
use super::files::Files;
use super::options::FlattenOptions;
use super::{
    Appearance, Color, Deserialize, Document, Node, NodeId, NodeKind, Paint, PathData, Rect, Result, Serialize, Session, Value, bad, effects,
    isolated_doc, json, roots_of, shape_node, str_param, targets,
};
use crate::cmd::edit::outermost;
use crate::cmd::patterncmds::RepeatExpansion;
use crate::cmd::{named_ids, switch_or};

/// What a flattening is asked to change.
pub(super) struct Targets {
    /// The objects, in paint order.
    pub(super) roots: Vec<NodeId>,
    /// The clipping layers whose clipping path and visible art are all targets: what that path paints
    /// with transparency, or where flat art of the layers above would cover it or go under it, is
    /// flattened with the art ([`flattened_clip_layers`]).
    pub(super) clip_layers: Vec<NodeId>,
}

/// The top-level objects among `ids` (or the selection), in paint order: a layer with transparency
/// of its own is one object ([`flattens_whole`]), other layers stand for their contents, those of
/// their sublayers included; hidden and locked objects and clipping paths are left alone. A layer
/// with transparency of its own that is targeted in the Layers panel counts with the selection while
/// all of its art is selected.
pub(super) fn target_roots(s: &Session, p: &Value) -> Result<Targets> {
    // Ruler guides are not art: they stay where they are.
    fn objects(d: &Document, n: &Node, layers: &mut HashSet<NodeId>, whole: &mut Vec<NodeId>, out: &mut Vec<NodeId>) {
        if !n.is_layer() {
            if !n.is_ruler_guide() {
                out.push(n.id);
            }
            return;
        }
        if !layers.insert(n.id) {
            return;
        }
        if flattens_whole(d, n) {
            whole.push(n.id);
        } else {
            n.children().into_iter().flatten().for_each(|c| objects(d, c, layers, whole, out));
        }
    }
    let st = s.doc()?;
    let d = &st.doc;
    let mut named = targets(s, p)?;
    if named_ids(p)?.is_none()
        && let Some(layer) = st.selection.target.and_then(|id| d.node(id)).filter(|n| n.is_layer() && flattens_whole(d, n))
    {
        let selected: HashSet<NodeId> = named.iter().copied().collect();
        // Paths made into guides leave the selection while guides are locked.
        if layer.layer_art(true).iter().all(|id| selected.contains(id) || d.node(*id).is_some_and(Node::is_guide)) {
            named.push(layer.id);
        }
    }
    let (mut layers, mut whole, mut ids) = (HashSet::new(), vec![], vec![]);
    for id in named {
        if let Some(n) = d.node(id) {
            objects(d, n, &mut layers, &mut whole, &mut ids);
        }
    }
    let mut keyed: Vec<(Vec<usize>, NodeId)> = ids.into_iter().filter_map(|id| d.index_path(id).map(|p| (p, id))).collect();
    keyed.sort();
    keyed.dedup();
    let mut roots = roots_of(d, keyed.into_iter().map(|(_, id)| id).collect());
    if !whole.is_empty() {
        roots.append(&mut whole);
        roots = outermost(d, roots);
        roots.sort_by_key(|id| d.index_path(*id));
    }
    Ok(flattenable(d, roots))
}

/// Whether layer `n` of `d` flattens as one object, with its own opacity, blend mode, opacity mask
/// and raster effects: it has such transparency, it paints, it is not a template, and its visible
/// art and that of its sublayers and groups is unlocked and in sublayers that print as it does, are
/// not templates and are above 0% opacity. Guides don't count. The art of a layer or sublayer at 0%
/// opacity stays: flattened with the layer, nothing of it would be left.
fn flattens_whole(d: &Document, n: &Node) -> bool {
    fn art(n: &Node) -> impl Iterator<Item = &Node> {
        n.children().into_iter().flatten().map(|c| &**c).filter(|c| c.visible && !c.is_guide())
    }
    fn unlocked(n: &Node, editable: &dyn Fn(NodeId) -> bool) -> bool {
        let kept = |c: &Node| if c.is_layer() { c.opacity <= 0.0 || output(c) != output(n) || !unlocked(c, editable) } else { holds_locked(c) };
        art(n).all(|c| editable(c.id) && !kept(c))
    }
    // Whether a group or other object holds visible locked art, at any depth.
    fn holds_locked(n: &Node) -> bool {
        art(n).any(|c| c.locked || holds_locked(c))
    }
    // Whether a layer prints and is a template.
    fn output(n: &Node) -> Option<(bool, bool)> {
        match &n.kind {
            NodeKind::Layer { printable, template, .. } => Some((*printable, *template)),
            _ => None,
        }
    }
    let editable = d.editable();
    n.opacity > 0.0 && !n.is_template() && composites(n) && d.is_visible(n.id) && editable(n.id) && paints(d, n) && unlocked(n, &editable)
}

/// Whether layer `n` has transparency of its own. Effects that only reshape its art are not
/// transparency.
fn composites(n: &Node) -> bool {
    if !n.shows_own_transparency() {
        return false;
    }
    let mut own = n.clone();
    own.appearance.effects.retain(|e| effects::is_raster(&e.id));
    for item in &mut own.appearance.items {
        item.effects_mut().retain(|e| effects::is_raster(&e.id));
    }
    own.shows_own_transparency()
}

/// Whether layer `n` of `d` holds visible art.
fn paints(d: &Document, n: &Node) -> bool {
    painted(n).is_some() && d.symbol_boxes().holds_art(n, &mut std::collections::HashMap::new())
}

/// What a report on the whole of `d` flattens, in paint order: the objects and sublayers directly
/// in its layers, each sublayer one object, and each layer with transparency of its own as one
/// object, as a PDF file without transparency flattens them. Hidden and locked ones and clipping
/// paths are left out.
fn document_targets(d: &Document) -> Targets {
    let mut roots = vec![];
    for l in &d.layers {
        if !l.is_template() && composites(l) && paints(d, l) {
            roots.push(l.id);
        } else {
            roots.extend(l.children().into_iter().flatten().filter(|c| !c.is_ruler_guide()).map(|c| c.id));
        }
    }
    flattenable(d, roots)
}

/// `roots` of `d` without the hidden and locked ones, and without clipping paths, which stay where
/// they clip, unless what one paints is flattened with all of its layer.
pub(super) fn flattenable(d: &Document, roots: Vec<NodeId>) -> Targets {
    let editable = d.editable();
    let targets: HashSet<NodeId> = roots.iter().copied().filter(|id| d.is_visible(*id) && editable(*id)).collect();
    let clipped_by = |id: NodeId| {
        d.parent_of(id).and_then(|p| d.node(p)).filter(|p| p.clips() && p.children().and_then(|c| c.first()).is_some_and(|c| c.id == id))
    };
    // Whether all the visible art in `n` is a target, itself or in a sublayer that is one, on layers
    // that print alike. Guides are not art, and a hidden sublayer is kept whole.
    fn all_targets(n: &Node, prints: bool, held: bool, targets: &HashSet<NodeId>) -> bool {
        let held = held || targets.contains(&n.id);
        match &n.kind {
            _ if n.is_guide() || !n.visible => true,
            NodeKind::Layer { children, printable, template, .. } => {
                !template && *printable == prints && children.iter().all(|c| all_targets(c, prints, held, targets))
            }
            _ => held,
        }
    }
    // Locked objects are left alone, hidden ones and guide paths too, which would move out of their
    // containers.
    let holds_locked = |n: &Node| {
        let mut locked = false;
        n.walk(&mut |c| locked |= c.locked && !c.is_ruler_guide());
        locked
    };
    let mut out = Targets { roots: vec![], clip_layers: vec![] };
    for id in roots.into_iter().filter(|id| targets.contains(id)) {
        let Some(holder) = clipped_by(id) else {
            out.roots.push(id);
            continue;
        };
        if let NodeKind::Layer { children, printable, .. } = &holder.kind
            && children.iter().all(|c| all_targets(c, *printable, false, &targets))
            && !holds_locked(holder)
        {
            out.clip_layers.push(holder.id);
        }
    }
    out
}

// ---------- preview ----------

/// What the Flattener Preview highlights.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Highlight {
    /// Nothing: the art in colour.
    #[default]
    None,
    /// Areas the raster/vector balance rasterizes whole.
    RasterizedRegions,
    /// Objects with transparency of their own.
    TransparentObjects,
    /// Every object flattening changes.
    AllAffected,
    /// Objects with pattern paint in the flattened art.
    ExpandedPatterns,
    /// Strokes that become filled outlines.
    OutlinedStrokes,
    /// Type that becomes outlines.
    OutlinedText,
    /// Every area that becomes an image.
    AllRasterized,
}

impl Highlight {
    pub const ALL: [Self; 8] = [
        Self::None,
        Self::RasterizedRegions,
        Self::TransparentObjects,
        Self::AllAffected,
        Self::ExpandedPatterns,
        Self::OutlinedStrokes,
        Self::OutlinedText,
        Self::AllRasterized,
    ];

    /// The id `flattener.preview` takes.
    pub fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::RasterizedRegions => "rasterizedRegions",
            Self::TransparentObjects => "transparentObjects",
            Self::AllAffected => "allAffected",
            Self::ExpandedPatterns => "expandedPatterns",
            Self::OutlinedStrokes => "outlinedStrokes",
            Self::OutlinedText => "outlinedText",
            Self::AllRasterized => "allRasterized",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None (Color Preview)",
            Self::RasterizedRegions => "Rasterized Complex Regions",
            Self::TransparentObjects => "Transparent Objects",
            Self::AllAffected => "All Affected Objects",
            Self::ExpandedPatterns => "Expanded Patterns",
            Self::OutlinedStrokes => "Outlined Strokes",
            Self::OutlinedText => "Outlined Text",
            Self::AllRasterized => "All Rasterized Regions",
        }
    }

    /// A highlight by id or label, any case.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        Self::ALL.into_iter().find(|h| h.id().eq_ignore_ascii_case(s) || h.label().eq_ignore_ascii_case(s))
    }
}

/// How the Flattener Preview treats overprints: kept as they are, simulated in the preview, or
/// dropped; only Preserve flattens with Preserve Overprints and Spot Colors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Overprints {
    #[default]
    Preserve,
    Simulate,
    Discard,
}

impl Overprints {
    pub const ALL: [Self; 3] = [Self::Preserve, Self::Simulate, Self::Discard];

    pub fn id(self) -> &'static str {
        match self {
            Self::Preserve => "preserve",
            Self::Simulate => "simulate",
            Self::Discard => "discard",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Preserve => "Preserve",
            Self::Simulate => "Simulate",
            Self::Discard => "Discard",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.id().eq_ignore_ascii_case(s.trim()) || o.label().eq_ignore_ascii_case(s.trim()))
    }
}

/// What flattening would do (Window → Flattener Preview, `flattener.preview`).
#[derive(Clone, Debug, Default)]
pub struct FlattenReport {
    /// The document the report was made from, when it is not the live one: without its template
    /// layers, with selected Repeat source copies placed, or with the art of clipping layers in the
    /// clip groups of `clip_groups`.
    prepared: Option<Document>,
    /// The clip groups of the scratch document that hold the art of a clipping layer, each with that
    /// layer ([`group_clip_layers`]).
    clip_groups: Vec<(NodeId, NodeId)>,
    /// Top-level objects with transparency of their own.
    pub transparent: Vec<NodeId>,
    /// Top-level objects flattening changes, including those changed by the outline and overprint
    /// options and the clip groups that receive the art of clipping layers.
    pub affected: Vec<NodeId>,
    /// Objects with pattern paint in the flattened art.
    pub patterns: Vec<NodeId>,
    /// Paths whose strokes become filled outlines, and placed documents whose files hold some.
    pub strokes: Vec<NodeId>,
    /// Type that becomes outlines, and placed documents whose files hold some.
    pub text: Vec<NodeId>,
    /// Areas the raster/vector balance rasterizes whole.
    pub complex: Vec<PathData>,
    /// Every area that becomes an image.
    pub rasterized: Vec<PathData>,
    /// Flat-colour regions made.
    pub vector: usize,
    /// Warning when flattening uses an outline that kept its inner lobes.
    pub warning: Option<&'static str>,
}

impl FlattenReport {
    /// The objects `h` highlights.
    pub fn objects(&self, h: Highlight) -> &[NodeId] {
        match h {
            Highlight::TransparentObjects => &self.transparent,
            Highlight::AllAffected => &self.affected,
            Highlight::ExpandedPatterns => &self.patterns,
            Highlight::OutlinedStrokes => &self.strokes,
            Highlight::OutlinedText => &self.text,
            _ => &[],
        }
    }

    /// The areas `h` highlights.
    pub fn areas(&self, h: Highlight) -> &[PathData] {
        match h {
            Highlight::RasterizedRegions => &self.complex,
            Highlight::AllRasterized => &self.rasterized,
            _ => &[],
        }
    }

    /// How many objects or areas each highlight shows.
    pub fn counts(&self) -> Value {
        json!({
            "transparentObjects": self.transparent.len(),
            "allAffected": self.affected.len(),
            "expandedPatterns": self.patterns.len(),
            "outlinedStrokes": self.strokes.len(),
            "outlinedText": self.text.len(),
            "rasterizedRegions": self.complex.len(),
            "allRasterized": self.rasterized.len(),
            "vectorRegions": self.vector,
        })
    }

    /// The report as `flattener.preview` answers: the highlighted objects (or areas) of `doc` and
    /// the counts, with a warning if an outline kept its inner lobes.
    pub fn to_json(&self, doc: &Document, h: Highlight) -> Value {
        let art = self.prepared.as_ref().unwrap_or(doc);
        let symbols = art.symbol_boxes();
        let ids = self.objects(h);
        let live_paths = (self.prepared.is_some() && !ids.is_empty()).then(|| doc.index_paths(ids.iter().copied()));
        let rect = |r: Rect| json!({"x": r.x0, "y": r.y0, "width": r.width(), "height": r.height()});
        // An object that holds other art too is measured without its symbol instances that draw nothing.
        let mut drawn: Vec<_> = ids.iter().filter_map(|id| art.node_arc(*id).cloned()).collect();
        art.empty_artless_objects(&mut drawn);
        let objects = drawn.iter().filter_map(|n| {
            let bounds = rect(n.visual_bounds_with(&symbols).or_else(|| art.node(n.id)?.visual_bounds_with(&symbols))?);
            Some(if let Some((_, layer)) = self.clip_groups.iter().find(|(group, _)| *group == n.id) {
                json!({"id": layer.0, "bounds": bounds})
            } else if live_paths.as_ref().is_none_or(|paths| paths.contains_key(&n.id)) {
                json!({"id": n.id.0, "bounds": bounds})
            } else {
                json!({"bounds": bounds})
            })
        });
        let areas = self.areas(h).iter().filter_map(|p| Some(json!({ "bounds": rect(p.bounds()?) })));
        let mut out = json!({"highlight": h.id(), "regions": objects.chain(areas).collect::<Vec<_>>(), "counts": self.counts()});
        if let Some(warning) = self.warning {
            out["warning"] = json!(warning);
        }
        out
    }

    /// The art `h` highlights, opaque, alone in a copy of `doc`: the objects and the areas (filled
    /// black). Its coverage is the highlight. `None` when nothing is highlighted.
    pub fn highlight_art(&self, doc: &Document, h: Highlight) -> Option<Document> {
        let doc = self.prepared.as_ref().unwrap_or(doc);
        let (ids, areas) = (self.objects(h), self.areas(h));
        if ids.is_empty() && areas.is_empty() {
            return None;
        }
        let mut tmp = doc.clone();
        let mut art: Vec<Node> = ids.iter().filter_map(|id| doc.node(*id).cloned()).collect();
        art.iter_mut().for_each(opaque);
        for path in areas {
            let mut n = shape_node(&mut tmp, path.clone(), None);
            n.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 0.0)), Paint::None, 0.0).into();
            art.push(n);
        }
        Some(isolated_doc(&tmp, art))
    }
}

/// What flattening `roots` of `doc` with `o` would do. With [`FlattenOptions::in_layers`], a layer of
/// `roots` that paints nothing counts as the objects in it ([`Plan::with_art_of_kept_layers`]).
/// Fails where flattening them would fail to outline art, also art without transparency that the
/// outline options change.
pub fn report(doc: &Document, roots: &[NodeId], o: &FlattenOptions) -> Result<FlattenReport> {
    let changed = |plan: Plan, d: &Document| if o.in_layers { plan.with_art_of_kept_layers(d, o) } else { plan };
    let mut placed = HashSet::new();
    let mut expansion = RepeatExpansion::new(&mut placed);
    if needs_selected_repeat_placement(doc, roots, o) {
        let mut prepared = doc.clone();
        let roots = place_selected_repeat_sources(&mut prepared, roots.to_vec(), o, &mut expansion)?;
        let mut result =
            report_with_plan(&prepared, o, &mut expansion, || Ok(changed(plan_placed_sources(&prepared, &roots, o, false)?, &prepared)))?;
        result.prepared = Some(prepared);
        return Ok(result);
    }
    report_with_plan(doc, o, &mut expansion, || Ok(changed(plan(doc, roots, o, false, None)?, doc)))
}

/// What flattening `targets` of `doc` with `o` would do. Fails as [`report`] does.
fn report_targets(doc: &Document, targets: Targets, o: &FlattenOptions) -> Result<FlattenReport> {
    let mut o = FlattenOptions { target_clip_layers: targets.clip_layers, ..o.clone() };
    let layers = flattened_clip_layers(doc, &o.target_clip_layers, &targets.roots, &o)?;
    if layers.is_empty() {
        return report(doc, &targets.roots, &o);
    }
    let mut prepared = doc.clone();
    let (roots, clip_groups) = group_clip_layers(&mut prepared, targets.roots, &layers);
    o.clip_layer_groups = clip_groups.iter().map(|(group, _)| *group).collect();
    let mut r = report(&prepared, &roots, &o)?;
    let prepared = r.prepared.get_or_insert(prepared);
    if !r.affected.is_empty() {
        // Flattening moves the clipping layers' art into clip groups when the plan changes the document.
        let mut affected: HashSet<_> = r.affected.iter().copied().collect();
        let count = r.affected.len();
        r.affected.extend(clip_groups.iter().map(|&(group, _)| group).filter(|&group| affected.insert(group)));
        if r.affected.len() != count {
            let paths = prepared.index_paths(r.affected.iter().copied());
            r.affected.sort_by_key(|id| paths.get(id));
        }
    }
    r.clip_groups = clip_groups;
    Ok(r)
}

/// Report the plan `make_plan` makes for `doc` with `o`, with a warning for any stroke outline
/// fallback. When the plan outlines kept objects, it is applied to a copy of `doc` with what is
/// left of `expansion`: only outlining them tells whether flattening refuses one.
fn report_with_plan(
    doc: &Document,
    o: &FlattenOptions,
    expansion: &mut RepeatExpansion<'_>,
    make_plan: impl FnOnce() -> Result<Plan>,
) -> Result<FlattenReport> {
    let (r, fallback) = with_lobe_fallback(|| -> Result<FlattenReport> {
        let mut plan = make_plan()?;
        let r = report_plan(doc, &plan);
        if (o.text_to_outlines || o.strokes_to_outlines) && plan.work.iter().any(|k| k.changes) {
            let mut d = doc.clone();
            if o.in_layers {
                group_flattened_layers(&mut d, &mut plan, o)?;
            }
            apply_with_repeat_placement(&mut d, &mut Selection::default(), plan, o, expansion, &mut LeftArt::default())?;
        }
        Ok(r)
    });
    let mut r = r?;
    r.warning = (fallback && !r.affected.is_empty()).then_some(STROKE_OUTLINE_LOBES);
    Ok(r)
}

/// What `plan` does to `doc`.
fn report_plan(doc: &Document, plan: &Plan) -> FlattenReport {
    let mut r = FlattenReport { transparent: plan.transparent.clone(), ..Default::default() };
    // Every object under `id` (but a compound path's own pieces), visible ones only.
    fn visit(n: &Node, f: &mut dyn FnMut(&Node)) {
        if !n.visible {
            return;
        }
        f(n);
        if !matches!(n.kind, NodeKind::Compound { .. }) {
            for c in n.children().into_iter().flatten() {
                visit(c, f);
            }
        }
    }
    let mut files = Files::new();
    let patterned = |p: &Paint| matches!(p, Paint::Pattern { .. });
    // The characters of type have fills and strokes of their own.
    let pattern = |n: &Node| {
        n.appearance.items.iter().any(|i| i.visible() && patterned(i.paint()))
            || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| {
                patterned(&r.style.fill) || (r.style.stroke_width > 0.0 && patterned(&r.style.stroke))
            }))
    };
    for f in &plan.flat {
        r.affected.extend(&f.roots);
        r.vector += f.regions.len();
        for root in f.roots.iter().filter_map(|id| doc.node(*id)) {
            visit(root, &mut |n| {
                // Flattened art is outlined throughout and its patterns become part of the image.
                if let NodeKind::PlacedDocument(p) = &n.kind {
                    // As a clipping path it only clips, by its box.
                    if !super::in_clipping_path(doc, n.id) {
                        let holds = files.placed(doc, p);
                        r.text.extend(holds.any_text.then_some(n.id));
                        r.strokes.extend(holds.any_strokes.then_some(n.id));
                    }
                } else if matches!(n.kind, NodeKind::Text(_)) {
                    r.text.push(n.id);
                } else if stroked(n) {
                    r.strokes.push(n.id);
                }
                if pattern(n) {
                    r.patterns.push(n.id);
                }
            });
        }
        if let Some(a) = &f.area {
            if a.whole {
                r.complex.push(a.outline());
            }
            r.rasterized.push(a.outline());
        }
    }
    for k in plan.work.iter().filter(|k| k.changes) {
        r.affected.push(k.id);
        r.text.extend(&k.shown_text);
        r.strokes.extend(&k.shown_strokes);
    }
    r.affected.sort_by_key(|id| doc.index_path(*id));
    r
}

impl Session {
    /// What flattening would do with the options `p` asks for (as `flattener.preview`): the
    /// options and the report.
    pub fn flattener_report(&self, p: &Value) -> Result<(FlattenOptions, FlattenReport)> {
        const C: &str = "flattener.preview";
        let trim = switch_or(p, "trimInnerStrokeLobes", trims_inner_lobes(), C)?;
        let mut o = self.flatten_options(p).map_err(|m| bad(C, m))?;
        if let Some(v) = str_param(p, "overprints") {
            let ov = Overprints::parse(v).ok_or_else(|| bad(C, format!("unknown overprints `{v}` (preserve, simulate or discard)")))?;
            o.preserve_overprints = ov == Overprints::Preserve;
        }
        let doc = &*self.doc()?.doc;
        // Objects given by id flatten as Object › Flatten Transparency flattens them. The whole
        // document flattens as an export flattens it, without its template layers.
        o.in_layers = named_ids(p)?.is_some();
        let (targets, art) = if o.in_layers {
            (target_roots(self, p)?, Cow::Borrowed(doc))
        } else {
            let art = doc.without_template_layers();
            // The template layers in `art` are hidden, so they keep no clipping layer from flattening.
            let mut targets = document_targets(&art);
            if matches!(art, Cow::Owned(_)) {
                // A layer, group, live object or symbol instance whose art is all in template layers
                // has nothing left to flatten.
                let (before, after) = (doc.symbol_boxes(), art.symbol_boxes());
                let (mut held, mut left) = (std::collections::HashMap::new(), std::collections::HashMap::new());
                targets.roots.retain(|&id| {
                    art.node(id).is_some_and(|n| after.holds_art(n, &mut left)) || !doc.node(id).is_some_and(|n| before.holds_art(n, &mut held))
                });
            }
            (targets, art)
        };
        let mut r = with_trim_inner_lobes(trim, || report_targets(&art, targets, &o))?;
        // The highlight and its bounds leave out the template layers too.
        if let Cow::Owned(art) = art {
            r.prepared.get_or_insert(art);
        }
        Ok((o, r))
    }
}

pub(super) fn preview(s: &mut Session, p: &Value) -> Result<Value> {
    let h = match str_param(p, "highlight") {
        Some(v) => Highlight::parse(v).ok_or_else(|| bad("flattener.preview", format!("unknown highlight `{v}`")))?,
        None => Highlight::None,
    };
    let (o, r) = s.flattener_report(p)?;
    let mut out = r.to_json(&s.doc()?.doc, h);
    out["options"] = serde_json::to_value(&o).unwrap_or_default();
    Ok(out)
}

/// A fallback appears in the preview only when flattening would change the document.
#[cfg(test)]
#[test]
fn preview_reports_stroke_outline_fallbacks() {
    use vectorcraft_render::effects::stroke::{note_lobe_fallback, with_trim_inner_lobes};

    let mut doc = Document::new(100.0, 100.0);
    let id = doc.alloc_id();
    let shape = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0));
    let n = Node::path(id, shape, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0));
    doc.insert(Some(doc.layers[0].id), 0, n).unwrap();
    with_trim_inner_lobes(true, || {
        let preview = |strokes_to_outlines| {
            let options = FlattenOptions { strokes_to_outlines, ..Default::default() };
            let mut placed = HashSet::new();
            report_with_plan(&doc, &options, &mut RepeatExpansion::new(&mut placed), || {
                note_lobe_fallback();
                plan(&doc, &[id], &options, false, None)
            })
            .unwrap()
        };
        let r = preview(true);
        assert_eq!(r.warning, Some(STROKE_OUTLINE_LOBES));
        assert_eq!(r.to_json(&doc, Highlight::None)["warning"], STROKE_OUTLINE_LOBES);

        let r = preview(false);
        assert!(r.to_json(&doc, Highlight::None).get("warning").is_none());
        let r = report(&doc, &[id], &FlattenOptions { strokes_to_outlines: true, ..Default::default() }).unwrap();
        assert!(r.to_json(&doc, Highlight::None).get("warning").is_none());
    });
}
