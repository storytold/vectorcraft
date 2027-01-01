use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use vectorcraft_brush::BrushLookup;
use vectorcraft_doc::{Selection, SymbolBoxes};
use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, with_lobe_fallback};

use super::analysis::painted;
use super::apply::{
    Applied, OverprintReport, Plan, apply_with_repeat_placement, drops_shown_overprint, flattened_clip_layers, flattens_own_look, group_clip_layers,
    group_flattened_layers, holds_visible_objects, knocks_out_nothing, needs_selected_repeat_placement, normalize_own_transparency, opaque,
    open_knockout_groups, paints_its_art, place_selected_repeat_sources, plan, plan_placed_sources, stroked,
};
use super::clear_art::{drawn_root, without_clear_art};
use super::files::Files;
use super::options::FlattenOptions;
use super::{
    Appearance, Arc, Color, Deserialize, Document, Knockout, Node, NodeId, NodeKind, Paint, PathData, Rect, Result, Serialize, Value, effects,
    isolated_doc, json, shape_node,
};
use crate::repeats::RepeatExpansion;

/// What a flattening is asked to change.
pub struct Targets {
    /// The objects, in paint order.
    pub roots: Vec<NodeId>,
    /// The clipping layers whose clipping path and visible art are all targets: what that path paints
    /// with transparency, or where flat art of the layers above would cover it or go under it, is
    /// flattened with the art ([`flattened_clip_layers`]).
    pub clip_layers: Vec<NodeId>,
}

/// Whether layer `n` of `d` flattens as one object, with its own opacity, blend mode, opacity mask
/// and raster effects: it has such transparency, it paints, it is not a template, and its visible
/// art and that of its sublayers and groups is unlocked and in sublayers that print as it does, are
/// not templates and are above 0% opacity. Guides don't count. The art of a layer or sublayer at 0%
/// opacity stays: flattened with the layer, nothing of it would be left.
pub fn flattens_whole(d: &Document, n: &Node) -> bool {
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
pub fn paints(d: &Document, n: &Node) -> bool {
    painted(n).is_some() && d.symbol_boxes().holds_art(n, &mut std::collections::HashMap::new())
}

/// Whether `n` holds visible art, including blend steps made from hidden keys or guides and regions made by visible clipping containers.
fn holds_painted_art<'a>(n: &'a Node, symbols: &SymbolBoxes<'a>, known: &mut HashMap<&'a str, bool>) -> bool {
    fn holds_visible_clip(n: &Node) -> bool {
        n.visible && (n.clips() || n.children().into_iter().flatten().any(|c| holds_visible_clip(c)))
    }

    (holds_visible_objects(n) || holds_visible_clip(n)) && symbols.holds_art(n, known)
}

/// Moves the art of each layer of `art` with a look that EPS and print output flatten in a group
/// ([`flattens_own_look`]) into such groups, those of objects that do not overlap apart: a layer whose
/// Isolate Blending or Knockout Group can change how its art looks, and one with effects that only
/// reshape it. The art of a layer with fills or strokes of its own moves too ([`paints_its_art`]): a
/// see-through object can reach what only they paint. A layer with transparency of its own
/// ([`composites`]) stays as it is, and so does one without a targeted object unless it has such paint
/// inside a clipping path that is targeted or hidden. Knockout Group that does not change the
/// art of its layer is turned off. In `targets`, the groups take the place of the objects in them. →
/// those groups.
fn group_layer_looks(art: &mut Cow<'_, Document>, targets: &mut Targets, o: &FlattenOptions) -> HashMap<NodeId, LayerGroup> {
    let brushes = BrushLookup::default();
    let mut objects: HashSet<NodeId> = targets.roots.iter().copied().collect();
    // The layers whose art moves into groups, by position: a group with a random effect takes the id of
    // its layer.
    let mut moved: HashMap<usize, NodeId> = HashMap::new();
    // The clipping paths that stand for the group that carries the paint of their layer.
    let mut clip_paths = HashSet::new();
    for i in 0..art.layers.len() {
        let layer = &art.layers[i];
        if composites(layer) {
            continue;
        }
        // An overprint that shows is of a fill or stroke that paints.
        let paints = paints_its_art(layer);
        if !layer.children().into_iter().flatten().any(|c| objects.contains(&c.id)) {
            // A hidden clipping path is not a target, but the layer's own fills and strokes paint inside it.
            let paints_clip = |clip: &Node| targets.clip_layers.contains(&layer.id) || (!clip.visible && all_art_targeted(layer, &objects));
            let Some(clip) = layer.clipping_path().filter(|clip| paints && paints_clip(clip)) else {
                continue;
            };
            clip_paths.insert(clip.id);
            objects.insert(clip.id);
            targets.roots.push(clip.id);
        }
        let (moves, idle) = (paints || flattens_own_look(layer, o, true), knocks_out_nothing(layer));
        if !moves && !idle {
            continue;
        }
        let mut layer = layer.clone();
        let l = Arc::make_mut(&mut layer);
        if idle {
            l.knockout = Knockout::Off;
        }
        let d = art.to_mut();
        if moves {
            moved.insert(i, l.id);
            normalize_own_transparency(d, l, o, &brushes, true);
        }
        d.layers[i] = layer;
    }
    let mut groups: HashMap<NodeId, LayerGroup> = HashMap::new();
    if moved.is_empty() {
        return groups;
    }
    // The clipping path of such a layer clips in the group.
    let moved_layers: HashSet<_> = moved.values().copied().collect();
    targets.clip_layers.retain(|id| !moved_layers.contains(id));
    let mut paths = art.index_paths(objects.iter().copied());
    let mut roots = vec![];
    let symbols = art.symbol_boxes();
    let mut known = HashMap::new();
    let mut group_paints = HashMap::new();
    for id in std::mem::take(&mut targets.roots) {
        let holder = paths.get(&id).filter(|p| p.len() > 2).and_then(|p| {
            let layer = *moved.get(&p[0])?;
            Some((layer, art.layers[p[0]].children()?.get(p[1])?, vec![p[0], p[1]]))
        });
        // A group that paints nothing leaves its members as individual targets, but for its clipping path.
        let Some((layer, g, path)) =
            holder.filter(|(_, g, _)| *group_paints.entry(g.id).or_insert_with(|| holds_painted_art(g, &symbols, &mut known)))
        else {
            if !clip_paths.contains(&id) {
                roots.push(id);
            }
            continue;
        };
        let group = groups.entry(g.id).or_insert_with(|| {
            roots.push(g.id);
            paths.insert(g.id, path);
            let whole = g.clips() || drops_shown_overprint(art, g, o);
            let only_member = if whole {
                None
            } else {
                let mut members = g.children().into_iter().flatten().filter(|c| !c.is_guide()).map(|c| c.id);
                members.next().filter(|id| members.next().is_none() && objects.contains(id))
            };
            LayerGroup { layer, only_member, objects: vec![] }
        });
        group.objects.push(id);
    }
    roots.sort_by_cached_key(|id| paths.get(id).cloned());
    targets.roots = roots;
    groups
}

/// A group of [`group_layer_looks`].
pub struct LayerGroup {
    /// The layer of the live document whose look it has.
    layer: NodeId,
    /// The ID of the group's only non-guide child, if that child is flattened, the group has
    /// no clipping path, and it loses no overprint of its own that shows. Otherwise the group is reported
    /// under the layer's ID.
    only_member: Option<NodeId>,
    /// The objects in it that are flattened, in paint order.
    pub(super) objects: Vec<NodeId>,
}

/// What a report on the whole of `doc` with `o` flattens, as EPS and print output do → the objects, the
/// groups of [`group_layer_looks`] among them, and the document that holds them: `doc` without its
/// template layers and the art that draws nothing ([`without_clear_art`]), with the fills hidden by Don't
/// Fill Open Paths removed before grouping, and with the art of layers in those groups.
pub fn whole_document<'a>(doc: &'a Document, o: &FlattenOptions) -> (Targets, HashMap<NodeId, LayerGroup>, Cow<'a, Document>) {
    let mut art = doc.without_template_layers();
    let drawn = match without_clear_art(&art) {
        Cow::Owned(drawn) => Some(drawn),
        Cow::Borrowed(_) => None,
    };
    if let Some(drawn) = drawn {
        art = Cow::Owned(drawn);
    }
    // The template layers in `art` are hidden, so they keep no clipping layer from flattening.
    let mut targets = document_targets(&art);
    if matches!(art, Cow::Owned(_)) {
        // A layer, group, live object or symbol instance whose art is all in template layers, or a
        // sublayer at 0% opacity, has nothing left to flatten.
        let (before, after) = (doc.symbol_boxes(), art.symbol_boxes());
        let (mut held, mut left) = (HashMap::new(), HashMap::new());
        targets.roots.retain(|&id| {
            art.node(id).is_some_and(|n| after.holds_art(n, &mut left)) || !doc.node(id).is_some_and(|n| before.holds_art(n, &mut held))
        });
    }
    let drawn = match art.with_open_fills_hidden() {
        Cow::Owned(drawn) => Some(drawn),
        Cow::Borrowed(_) => None,
    };
    if let Some(drawn) = drawn {
        art = Cow::Owned(drawn);
    }
    let groups = group_layer_looks(&mut art, &mut targets, o);
    (targets, groups, art)
}

/// What a report on the whole of `d` flattens, in paint order: the objects and sublayers directly
/// in its layers, each sublayer one object, and each layer with transparency of its own as one
/// object. Hidden and locked ones, clipping paths and layers at 0% opacity are left out.
pub fn document_targets(d: &Document) -> Targets {
    let mut roots = vec![];
    // The art of a layer at 0% opacity does not draw, and EPS and print output do not flatten it.
    for l in d.layers.iter().filter(|l| l.opacity > 0.0) {
        if !l.is_template() && composites(l) && paints(d, l) {
            roots.push(l.id);
        } else {
            roots.extend(l.children().into_iter().flatten().filter(|c| !c.is_ruler_guide()).map(|c| c.id));
        }
    }
    flattenable(d, roots)
}

/// `roots` of `d` without the hidden and locked ones and guides, and without clipping paths, which stay
/// where they clip, unless what one paints is flattened with all of its layer.
pub fn flattenable(d: &Document, roots: Vec<NodeId>) -> Targets {
    let editable = d.editable();
    let targets: HashSet<NodeId> = roots.iter().copied().filter(|id| d.is_visible(*id) && editable(*id)).collect();
    let mut clips = vectorcraft_doc::ClippingPathCache::default();
    let mut clipped_by = |id: NodeId| d.parent_of(id).filter(|p| clips.get(d, *p) == Some(id)).and_then(|p| d.node(p));
    let mut out = Targets { roots: vec![], clip_layers: vec![] };
    for id in roots.into_iter().filter(|id| targets.contains(id)) {
        let Some(holder) = clipped_by(id) else {
            if !d.node(id).is_some_and(Node::is_guide) {
                out.roots.push(id);
            }
            continue;
        };
        if all_art_targeted(holder, &targets) {
            out.clip_layers.push(holder.id);
        }
    }
    // A layer comes before those inside it, whose clipping paths can lie below its own.
    out.clip_layers.sort_by_cached_key(|id| d.index_path(*id));
    out
}

/// Whether `n` is a layer whose visible art is all among `targets`, itself or in a sublayer that is one,
/// on layers that print alike, and that holds nothing locked. Guides are not art, and a hidden sublayer
/// is kept whole. Locked objects are left alone, hidden ones and guide paths too, which would move out
/// of their containers.
fn all_art_targeted(n: &Node, targets: &HashSet<NodeId>) -> bool {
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

    let NodeKind::Layer { children, printable, .. } = &n.kind else { return false };
    let mut locked = false;
    n.walk(&mut |c| locked |= c.locked && !c.is_ruler_guide());
    !locked && children.iter().all(|c| all_targets(c, *printable, false, targets))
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
    /// layers, without fills hidden by Don't Fill Open Paths, with selected Repeat source copies
    /// placed, or with the art of layers in the groups of `layer_groups`.
    pub prepared: Option<Document>,
    /// The groups of the scratch document that hold art of a layer ([`group_clip_layers`],
    /// [`group_layer_looks`]), each with that layer of the live document.
    layer_groups: HashMap<NodeId, NodeId>,
    /// The entries in `layer_groups` that are reported under their only member's ID, mapped to that ID
    /// ([`LayerGroup::only_member`]).
    only_members: HashMap<NodeId, NodeId>,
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
    /// The images of art that connected transparency splits into more regions than the raster/vector
    /// balance allows (at 0, of all the art), and of art whose regions can't be made.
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
        let art = &*self.prepared.as_ref().unwrap_or(doc).with_open_fills_hidden();
        let symbols = art.symbol_boxes();
        let ids = self.objects(h);
        // A pattern of the group itself is the layer's, also when the group counts as its only member.
        let member = |id: NodeId| self.only_members.get(&id).filter(|_| h != Highlight::ExpandedPatterns);
        let shown_as = |id: NodeId| member(id).or_else(|| self.layer_groups.get(&id)).copied().unwrap_or(id);
        let live_paths = (self.prepared.is_some() && !ids.is_empty()).then(|| doc.index_paths(ids.iter().map(|id| shown_as(*id))));
        let rect = |r: Rect| json!({"x": r.x0, "y": r.y0, "width": r.width(), "height": r.height()});
        // An object that holds other art too is measured without its symbol instances that draw nothing.
        let mut drawn: Vec<_> = ids.iter().filter_map(|id| art.node_arc(*id).cloned()).collect();
        art.empty_artless_objects(&mut drawn);
        let reshaped = reshaped_members(art, &symbols, ids);
        let measure = |n: &Node| drawn_box(&symbols, n);
        let objects = drawn.iter().filter_map(|n| {
            let bounds = reshaped.get(&n.id).copied().or_else(|| measure(n)).or_else(|| measure(art.node(n.id)?));
            let bounds = rect(bounds?);
            let id = shown_as(n.id);
            Some(if live_paths.as_ref().is_none_or(|paths| paths.contains_key(&id)) {
                json!({"id": id.0, "bounds": bounds})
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
        let mut art = highlighted_members(doc, ids);
        art.iter_mut().for_each(opaque);
        for path in areas {
            let mut n = shape_node(&mut tmp, path.clone(), None);
            n.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 0.0)), Paint::None, 0.0).into();
            art.push(n);
        }
        Some(isolated_doc(&tmp, art))
    }
}

/// Where the canvas draws `n` with its effects. The paths made into guides in it draw nothing: they count
/// for those effects only. Art that draws nothing, and art whose effects make more copies than an export
/// writes, has the box of its objects without the effects.
fn drawn_box(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let drawn = vectorcraft_render::measured_within_limit(symbols, n, unlimited_box);
    drawn.flatten().or_else(|| n.without_guides().as_ref().unwrap_or(n).visual_bounds_with(symbols))
}

/// [`drawn_box`] without its limit. `None` when `n` draws nothing.
fn unlimited_box(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    vectorcraft_render::drawn_bounds_without_guides_with(symbols, &pathfinder_art(symbols, n))
}

/// Group or layer `n` of `d` as its effects draw it, evaluated for a measurement.
fn measure_container(d: &Document, n: &Node) -> Option<Node> {
    effects::measuring_effects(|| effects::measuring_three_d_members(|| effects::drawn_container(Some(d), n)))
}

/// `n` with each group and layer in it that has a Pathfinder effect, `n` too, as the art that the effect
/// leaves. Clipping paths, the art in live objects and groups whose effect can't be evaluated stay as they
/// are.
fn pathfinder_art<'a>(symbols: &SymbolBoxes, n: &'a Node) -> Cow<'a, Node> {
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        return Cow::Borrowed(n);
    }
    let evaluated = if effects::has_pathfinder(n) { measure_container(symbols.document(), n) } else { None };
    let mut art = evaluated.map_or(Cow::Borrowed(n), Cow::Owned);
    let clip = art.clipping_path_index();
    let children = art.children().into_iter().flatten().enumerate();
    let changed: Vec<(usize, Node)> = children
        .filter(|(i, _)| Some(*i) != clip)
        .filter_map(|(i, c)| match pathfinder_art(symbols, c) {
            Cow::Owned(child) => Some((i, child)),
            Cow::Borrowed(_) => None,
        })
        .collect();
    if !changed.is_empty()
        && let Some(children) = art.to_mut().children_mut()
    {
        for (i, child) in changed {
            children[i] = Arc::new(child);
        }
    }
    art
}

/// Whether `n` is a group or layer with a geometry or Pathfinder effect.
fn reshapes_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && (effects::has_geometry(&n.appearance.effects) || effects::has_pathfinder(n))
}

/// Group the listed objects by their outermost ancestor with geometry or Pathfinder effects.
fn reshaping_holders<'a>(d: &'a Document, ids: &[NodeId]) -> HashMap<NodeId, (&'a Node, HashSet<NodeId>)> {
    let holder = |path: &[usize]| {
        let (first, rest) = path.split_first()?;
        let mut n = &**d.layers.get(*first)?;
        for i in rest {
            if reshapes_members(n) {
                return Some(n);
            }
            n = &**n.children()?.get(*i)?;
        }
        None
    };
    let mut holders: HashMap<NodeId, (&Node, HashSet<NodeId>)> = HashMap::new();
    for (id, path) in d.index_paths(ids.iter().copied()) {
        if let Some(n) = holder(&path) {
            holders.entry(n.id).or_insert_with(|| (n, HashSet::new())).1.insert(id);
        }
    }
    holders
}

/// Visit each listed piece in paint order. A piece includes its descendants with the same ID.
fn visit_member_pieces(art: &Node, members: &HashSet<NodeId>, evaluate: impl Fn(&Node) -> Option<Node>, mut visit: impl FnMut(&Node)) {
    fn walk(
        n: &Node,
        members: &HashSet<NodeId>,
        ancestors: &mut HashSet<NodeId>,
        evaluate: &impl Fn(&Node) -> Option<Node>,
        visit: &mut impl FnMut(&Node),
    ) {
        let outer = members.contains(&n.id) && ancestors.insert(n.id);
        if outer {
            visit(n);
        }
        for child in n.children().into_iter().flatten() {
            // Evaluate each child once and continue with the children of its result.
            let drawn = if reshapes_members(child) { evaluate(child) } else { None };
            walk(drawn.as_ref().unwrap_or(child), members, ancestors, evaluate, visit);
        }
        if outer {
            ancestors.remove(&n.id);
        }
    }

    walk(art, members, &mut HashSet::new(), &evaluate, &mut visit);
}

/// Measure the evaluated pieces of each listed object without clipping them to its ancestors.
/// Omit objects with no piece and holders whose effects exceed the copy limit.
fn reshaped_members(d: &Document, symbols: &SymbolBoxes, ids: &[NodeId]) -> HashMap<NodeId, Rect> {
    let mut boxes = HashMap::new();
    for (n, members) in reshaping_holders(d, ids).into_values() {
        let measured = vectorcraft_render::measured_within_limit(symbols, n, |symbols, n| {
            let mut pieces: HashMap<NodeId, Rect> = HashMap::new();
            let evaluate = |n: &Node| measure_container(d, n);
            if let Some(drawn) = evaluate(n) {
                visit_member_pieces(&drawn, &members, evaluate, |piece| {
                    if let Some(b) = unlimited_box(symbols, piece) {
                        pieces.entry(piece.id).and_modify(|all| *all = all.union(b)).or_insert(b);
                    }
                });
            }
            pieces
        });
        boxes.extend(measured.into_iter().flatten());
    }
    boxes
}

/// Use the pieces each holder draws. Use the original object when it has no evaluated piece.
fn highlighted_members(doc: &Document, ids: &[NodeId]) -> Vec<Node> {
    if ids.is_empty() {
        return Vec::new();
    }
    let drawn = doc.with_open_fills_hidden();
    let mut pieces: HashMap<NodeId, Vec<Node>> = HashMap::new();
    for (holder, members) in reshaping_holders(&drawn, ids).into_values() {
        let evaluated = vectorcraft_render::evaluated_within_limit(holder, || {
            let evaluate = |n: &Node| effects::drawing_three_d_members(false, || effects::drawn_container(Some(&drawn), n));
            let mut found = Vec::new();
            if let Some(art) = evaluate(holder) {
                visit_member_pieces(&art, &members, evaluate, |piece| found.push(piece.clone()));
            }
            found
        });
        for piece in evaluated.into_iter().flatten() {
            pieces.entry(piece.id).or_default().push(piece);
        }
    }
    let mut art = Vec::new();
    for id in ids {
        if let Some(evaluated) = pieces.get(id) {
            art.extend_from_slice(evaluated);
        } else if let Some(n) = doc.node(*id) {
            art.push(n.clone());
        }
    }
    art
}

/// What flattening `roots` of `doc` with `o` would do. With [`FlattenOptions::in_layers`], a layer of
/// `roots` that paints nothing counts as the objects in it ([`Plan::with_art_of_kept_layers`]).
/// Fails where flattening them would fail to outline art, also art without transparency that the
/// outline options change.
pub fn report(doc: &Document, roots: &[NodeId], o: &FlattenOptions) -> Result<FlattenReport> {
    report_with_groups(doc, roots, &HashMap::new(), o)
}

/// [`report`] where the objects in each of `groups` ([`group_layer_looks`]) that has nothing to flatten
/// count one by one ([`Plan::with_objects_of_kept_groups`]).
fn report_with_groups(doc: &Document, roots: &[NodeId], groups: &HashMap<NodeId, LayerGroup>, o: &FlattenOptions) -> Result<FlattenReport> {
    let changed = |plan: Plan, d: &Document| -> Result<Plan> {
        if o.in_layers {
            Ok(plan.with_art_of_kept_layers(d, o))
        } else if groups.is_empty() {
            Ok(plan)
        } else {
            plan.with_objects_of_kept_groups(d, o, groups)
        }
    };
    let mut placed = HashSet::new();
    let mut expansion = RepeatExpansion::new(&mut placed);
    if needs_selected_repeat_placement(doc, roots, o) {
        let mut prepared = doc.clone();
        let roots = place_selected_repeat_sources(&mut prepared, roots.to_vec(), &mut vec![], o, &mut expansion)?;
        let mut result = report_with_plan(&prepared, o, &mut expansion, || changed(plan_placed_sources(&prepared, &roots, o, false)?, &prepared))?;
        result.prepared = Some(prepared);
        return Ok(result);
    }
    report_with_plan(doc, o, &mut expansion, || changed(plan(doc, roots, o, false, None)?, doc))
}

/// What flattening `targets` of `doc`, with `groups` ([`group_layer_looks`]) among them, with `o` would
/// do. Fails as [`report`] does.
pub fn report_targets(doc: &Document, targets: Targets, groups: &HashMap<NodeId, LayerGroup>, o: &FlattenOptions) -> Result<FlattenReport> {
    let mut o = FlattenOptions { target_clip_layers: targets.clip_layers, ..o.clone() };
    let layers = flattened_clip_layers(doc, &o.target_clip_layers, &targets.roots, &o, None)?;
    // Objects flatten in their layers as Object › Flatten Transparency takes them out of their groups.
    let opened = |d: &Document, roots: Vec<NodeId>, o: &FlattenOptions| -> Result<Vec<NodeId>> {
        // The report warns of a stroke outline fallback in its own plan.
        if o.in_layers { Ok(effects::stroke::without_lobe_fallback(|| open_knockout_groups(d, roots, o))?.0) } else { Ok(roots) }
    };
    let mut r = if layers.is_empty() {
        report_with_groups(doc, &opened(doc, targets.roots, &o)?, groups, &o)?
    } else {
        let mut prepared = doc.clone();
        let (roots, clip_groups) = group_clip_layers(&mut prepared, targets.roots, &layers);
        o.clip_layer_groups = clip_groups.iter().map(|(group, _)| *group).collect();
        let mut r = report_with_groups(&prepared, &opened(&prepared, roots, &o)?, groups, &o)?;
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
        r.layer_groups.extend(clip_groups);
        r
    };
    r.layer_groups.extend(groups.iter().map(|(id, g)| (*id, g.layer)));
    r.only_members = groups.iter().filter_map(|(id, g)| g.only_member.map(|member| (*id, member))).collect();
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
        let r = report_plan(doc, &plan, o.in_layers);
        if (o.text_to_outlines || o.strokes_to_outlines) && plan.work.iter().any(|k| k.changes) {
            let mut d = doc.clone();
            if o.in_layers {
                group_flattened_layers(&mut d, &mut plan, o)?;
            }
            apply_with_repeat_placement(&mut d, &mut Selection::default(), plan, o, expansion, &mut Applied::default())?;
        }
        Ok(r)
    });
    let mut r = r?;
    r.warning = (fallback && !r.affected.is_empty()).then_some(STROKE_OUTLINE_LOBES);
    Ok(r)
}

/// What `plan` does to `doc`, without the art in its objects that draws nothing ([`drawn_root`] with
/// `keeps_wraps`).
fn report_plan(doc: &Document, plan: &Plan, keeps_wraps: bool) -> FlattenReport {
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
        for root in f.roots.iter().filter_map(|id| drawn_root(doc, *id, keeps_wraps)) {
            visit(&root, &mut |n| {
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
        for image in &f.images {
            let outline = image.area.outline();
            if image.area.whole {
                r.complex.push(outline.clone());
            }
            r.rasterized.push(outline);
        }
    }
    let mut overprints = OverprintReport::new(doc);
    for k in plan.work.iter().filter(|k| k.changes_look(&mut overprints)) {
        r.affected.push(k.id);
        r.text.extend(&k.shown_text);
        r.strokes.extend(&k.shown_strokes);
    }
    r.affected.sort_by_key(|id| doc.index_path(*id));
    r
}

/// A member of a group with a Crop effect has the box of the piece that the effect leaves of it, moved by the
/// Transform effect after it. The front member, which leaves no piece, has no box.
#[cfg(test)]
#[test]
fn a_member_of_a_pathfinder_group_is_measured_by_the_piece_the_effect_leaves() {
    let mut doc = Document::new(100.0, 100.0);
    let square = |id: u64, x: f64| {
        let shape = craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0));
        Arc::new(Node::path(NodeId(id), shape, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    };
    let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut group = Node::group(NodeId(102), vec![square(100, 0.0), square(101, 20.0)]);
    group.appearance.effects = vec![effect("pathfinder.crop", json!({"afterPaint": false}))];
    doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
    let ids = [NodeId(100), NodeId(101)];
    // To a thousandth of a point.
    let boxes = |doc: &Document| -> Vec<(u64, [f64; 4])> {
        let boxes = reshaped_members(doc, &doc.symbol_boxes(), &ids);
        boxes.into_iter().map(|(id, b)| (id.0, [b.x0, b.y0, b.x1, b.y1].map(|v| (v * 1000.0).round() / 1000.0))).collect()
    };
    assert_eq!(boxes(&doc), [(100, [20.0, 0.0, 40.0, 40.0])]);
    doc.node_mut(NodeId(102)).unwrap().appearance.effects.push(effect("distort.transform", json!({"moveH": 30})));
    assert_eq!(boxes(&doc), [(100, [50.0, 0.0, 70.0, 40.0])]);

    let report = FlattenReport { affected: vec![NodeId(100)], ..FlattenReport::default() };
    let highlight = report.highlight_art(&doc, Highlight::AllAffected).unwrap();
    let bounds = highlight.layers[0].visual_bounds_with(&highlight.symbol_boxes()).unwrap();
    let edges = [bounds.x0, bounds.y0, bounds.x1, bounds.y1].map(|v| (v * 1000.0).round() / 1000.0);
    assert_eq!(edges, [50.0, 0.0, 70.0, 40.0]);
}

/// Crop removes the shadow of a member outside the crop and keeps the group's own shadow.
#[cfg(test)]
#[test]
fn a_cropped_group_is_measured_with_only_the_shadow_it_draws() {
    let doc = Document::new(100.0, 100.0);
    let square = |id, x| {
        let shape = craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0));
        Node::path(NodeId(id), shape, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    };
    let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let shadow = |x| effect("stylize.dropShadow", json!({"x": x, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}));
    let mut outside = square(100, 80.0);
    outside.appearance.effects.push(shadow(200));
    let mut group = Node::group(NodeId(103), vec![Arc::new(outside), Arc::new(square(101, 0.0)), Arc::new(square(102, 20.0))]);
    group.appearance.effects.push(effect("pathfinder.crop", json!({"afterPaint": false})));
    let symbols = doc.symbol_boxes();
    let edges = |n: &Node| {
        let b = drawn_box(&symbols, n).unwrap();
        [b.x0, b.y0, b.x1, b.y1].map(|v| (v * 1000.0).round() / 1000.0)
    };
    assert_eq!(edges(&group), [20.0, 0.0, 40.0, 40.0]);

    group.appearance.effects.push(shadow(30));
    let inner = Node::group(NodeId(104), vec![Arc::new(group)]);
    let outer = Node::group(NodeId(105), vec![Arc::new(inner)]);
    assert_eq!(edges(&outer), [-10.0, -30.0, 70.0, 70.0]);
}

/// A group whose Transform effect makes 9 copies of its square, each 10 pt further right, beside a path made
/// into a guide. With no room for the copies the box is that of the square alone.
#[cfg(test)]
#[test]
fn a_group_past_the_copy_limit_is_measured_without_its_effects_and_guides() {
    let doc = Document::new(200.0, 200.0);
    let shape = |id, width| {
        let shape = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, width, 10.0));
        Node::path(NodeId(id), shape, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    };
    let mut guide_path = shape(2, 150.0);
    let NodeKind::Path { guide, .. } = &mut guide_path.kind else { panic!("a path") };
    *guide = true;
    let mut group = Node::group(NodeId(3), vec![Arc::new(shape(1, 10.0)), Arc::new(guide_path)]);
    let params = json!({"moveH": 10, "copies": 9});
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let symbols = doc.symbol_boxes();
    let width = |mut room: usize| {
        let mut measured = None;
        // The box is there also when the copies do not fit, which gives `None` here.
        let _ = vectorcraft_doc::live::with_placement_work(&mut room, || {
            measured = drawn_box(&symbols, &group);
            ((), 0)
        });
        (measured.unwrap().width() * 1000.0).round() / 1000.0
    };
    assert_eq!([width(1000), width(5)], [100.0, 10.0]);
}

/// Trap keeps the inner group, whose Transform moves the bounds and highlight of its stroked member.
#[cfg(test)]
#[test]
fn a_member_of_a_group_kept_by_trap_is_measured_and_highlighted_after_its_transform() {
    let mut doc = Document::new(100.0, 100.0);
    let id = doc.alloc_id();
    let shape = craft_geom::shapes::rectangle(Rect::new(10.0, 20.0, 30.0, 50.0));
    let path = Node::path(id, shape, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0));
    let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut inner = Node::group(doc.alloc_id(), vec![Arc::new(path)]);
    inner.appearance.effects = vec![effect("distort.transform", json!({"moveH": 40}))];
    let mut outer = Node::group(doc.alloc_id(), vec![Arc::new(inner)]);
    outer.appearance.effects = vec![effect("pathfinder.trap", json!({}))];
    doc.insert(Some(doc.layers[0].id), 0, outer).unwrap();

    let edges = |b: Rect| [b.x0, b.y0, b.x1, b.y1].map(|v| (v * 1000.0).round() / 1000.0);
    let expected = [49.0, 19.0, 71.0, 51.0];
    let boxes = reshaped_members(&doc, &doc.symbol_boxes(), &[id]);
    assert_eq!(edges(boxes[&id]), expected);

    let report = FlattenReport { affected: vec![id], ..FlattenReport::default() };
    let highlight = report.highlight_art(&doc, Highlight::AllAffected).unwrap();
    let bounds = highlight.layers[0].visual_bounds_with(&highlight.symbol_boxes()).unwrap();
    assert_eq!(edges(bounds), expected);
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
