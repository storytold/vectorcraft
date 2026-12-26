//! Object → Expand: live shapes, type and effects (Object), strokes (Stroke) and gradient and pattern
//! fills (Fill) into plain art in one undo step; blends, repeats and Intertwine groups become groups of their steps, of their instances and of what they draw. Placed documents (Object) become editable copies of the
//! art they show, their resources joining the document. Symbol instances (Object) become their art,
//! as Break Link to Symbol places it. Gradient meshes (Object) become groups of flat-colored pieces,
//! cut and colored as in SVG export. A linear or radial gradient fill becomes a
//! gradient mesh, or solid strips / concentric ellipses, inside a clip group shaped like the object; a freeform
//! gradient becomes a mesh shaped like the object. A pattern fill becomes the tiles it paints inside a clip
//! group shaped like the object. Create Gradient Mesh shares the sampling. A dimension whose art
//! Expand changes becomes a plain group of that art, except one selected with art it measures,
//! which Expand leaves as it is.

mod own_paint;

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathData, Point, Rect, SubPath, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_color::freeform::spread_scale;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::appearance::{AppearanceItem, FillLayer, StrokeLayer};
use vectorcraft_doc::live::{GradientMesh, is_live};
use vectorcraft_doc::pattern::{MAX_TILE_WORK, PatternDef, art_size, place_art};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, RepeatKind, RepeatSpec, Scaling, Symbol, TextObject};

use super::brushsym::InstanceClip;
use super::dimension::EndedLink;
use super::edit::selected_roots;
use super::effectcmd::{
    EFFECT_INCOMPLETE, EFFECTS_LEFT, PATTERN_NESTING_LIMIT, PATTERNS_LEFT, RASTER_EFFECTS_LEFT, STROKE_TOO_COMPLEX, STROKES_LEFT,
};
use super::intertwine::Arrivals;
use super::menucmds::{run_raw, squash};
use super::object::as_clipping_path;
use super::pathops::{
    assemble, node_path, outlinable, replace_leaves, stroke_brush, styled_copy, try_outline_strokes, with_transparency, with_trim_param,
};
use super::place::document::Passes;
use super::{CommandSpec, EngineError, Result, Session, bad, cmd, has_selection, number_or, switch_or, text_param};

use own_paint::{Kept, Step};
pub(super) use own_paint::{PaintScope, before_samples, before_steps};
pub(crate) use vectorcraft_render::effects::is_id_seeded as seeded;

const C: &str = "object.expand";
/// Expand Gradient To → Specify … Objects: the default and the most.
pub const DEFAULT_STEPS: u32 = 255;
pub const MAX_STEPS: u32 = 1000;
/// Rows and columns of the mesh a freeform gradient expands to.
const FREEFORM_MESH: u32 = 8;
/// Columns (around the centre) of the mesh a radial gradient expands to.
const RADIAL_MESH_COLS: usize = 8;
/// Largest turn between a conic gradient's mesh columns, so their straight outer edges stay
/// close enough to a circle to reach past the box.
const CONIC_MESH_GAP: f64 = 1.0 / 32.0;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.expand",
            "Expand…",
            ["Object"],
            None,
            "{trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry), object?: true (symbol instances without effects (their fills' and strokes' included) and not in perspective → their art, as Break Link to Symbol places it (the instances that art holds stay instances, and so does an instance that is a clipping path or in one, where it adds nothing to the region: one in an envelope there stays undistorted, and a repeat's copies with sampled colors stay linked), type → outlines (its own fills and strokes on paths of its whole outline, which Fill and Stroke expand; Expand fails and changes nothing if a perspective type object's geometry effects are too complex to apply in full or their plug-in fails, is missing or is turned off, or if the art of an inline graphic they reshape can't be made in full), live shapes → paths, effects baked, blends → groups of their steps, including blends inside generated steps (too many generated objects fail the entire Expand), repeats → groups of their instances, Intertwine groups → groups of their objects and of the parts drawn over the others (clip groups), gradient meshes → groups of flat-colored pieces in their place (as object.mesh.expand), envelopes → their distorted content, placed documents → editable copies of their art, as placing the file without link gives, its symbols, patterns, swatches and images joining the document (in a clipping path, clipped to their frames, by which the path keeps clipping; a blend that holds placed documents → its steps first, so each step is a copy placed as the canvas draws it, the strokes, effects, pattern tiles and opacity masks in the art of its symbols included. A symbol whose art changes for the copies' sizes, turns or places joins as several definitions; Expand fails and changes nothing past 4,096 of them (1024 when all the copies have one place, turn and size, and for the copies outside the art of symbol instances when those do) besides one for each symbol of the file, or past the size limits for placing a file's symbols). Expand fails and changes nothing if that, or the tiles of a pattern fill, puts an object that object.intertwine.make refuses in an Intertwine group that stays one (the repeats and Intertwine groups in the art of placed documents and symbol instances become plain groups first). With Object on and Stroke off, Expand fails if a stroke too complex to outline or a geometry effect that can't be applied in full stops Expand Appearance and no other step changes the art. Expand fails and changes nothing if an envelope's content has a geometry effect that can't be applied in full), fill?: true (gradient fills → `gradient` art, pattern fills → their tiles in a clip group shaped like the object. A pattern fill stays a pattern fill when placing its tiles needs the outline of a stroke that is too complex to outline, or when its tiles would hold more than 10,000,000 objects, path and mesh points and bytes of text, with the art of their opacity masks. A path whose geometry effects can't be applied in full keeps its gradient and pattern fills, with a warning, or an error when nothing else changes), stroke?: true (strokes → filled outlines, the stroked paths that baking effects leaves included; with Stroke on, Expand fails and changes nothing if a path's stroke is too complex to outline or a geometry effect on a path with strokes can't be applied in full), gradient?: \"objects\" (default: `steps` solid strips, concentric ellipses for radial gradients, wedges around the center for conic ones, nested squares for diamond ones) | \"mesh\" (a gradient mesh); both in a clip group shaped like the object (freeform gradients always become a mesh shaped like it), steps?: 1..1000 (255; a gradient that repeats or reflects gets the same whole number of them in each run, at least one, so a run starts on an object's edge; one that needs more than 256 runs across the box stays a gradient)} one undo step; a dimension whose art an option changes becomes a plain group of its art, except one selected with art it measures, directly or in groups without fills, strokes or effects of their own: its lines and label stay as they are, and if the new art no longer fits its link it stays where it was, no longer linked. The art looks as before: where the fills and strokes of a group or layer would paint other shapes once Object expands what it holds, they become paths among its members first; when they can't (the group is not selected, or its effects reshape its members), those objects stay live, listed in `leftLive`, and Expand fails when nothing else changes → {ids, linkedSampledSymbols?, leftLive?, warning? (a stroke outline was too complex to trim, from Expand Appearance, fills left because a geometry effect could not be applied in full, sampled symbol copies stayed linked, or objects stayed live), warningDetails? (the same warnings as separate strings)}",
            has_selection,
            expand
        ),
        cmd!(
            query "object.expand.info",
            "Expand Options",
            [],
            None,
            "{} what each Expand option would change in the selection → {object, fill, stroke, gradient, appearance, symbolArt?: {fill, stroke, gradient}} (true: something to expand; gradient: a gradient fill that Fill expands (in type, on the outline Object makes of a character, or of the whole type for the type object's own fills), which Expand Gradient To applies to; appearance: appearance attributes Expand Appearance expands first, for which Object › Expand… is dimmed in the menus, as it is when object, fill and stroke are all false; symbolArt, when the selection holds symbol instances that Object expands, or when a group whose own fills and strokes it turns into paths adds a stroke, a gradient fill or a pattern fill that nothing else in the selection has: true when only their art or that group holds it, which Fill and Stroke reach only with Object on)",
            has_selection,
            |s, _| {
                let roots = selected_roots(s)?;
                let d = super::dimension::without_kept(&s.doc()?.doc, &roots);
                let mut e = Expandable::of(&d, &roots);
                e.add_group_paint(&d, &roots);
                let mut info =
                    json!({"object": e.object(), "fill": e.fill, "stroke": e.stroke, "gradient": e.gradient, "appearance": has_appearance(s)});
                if e.symbols || e.symbol_art.contains(&true) {
                    let [fill, stroke, gradient] = e.symbol_art;
                    info["symbolArt"] = json!({"fill": fill, "stroke": stroke, "gradient": gradient});
                }
                Ok(info)
            }
        ),
    ]
}

/// Has the selection appearance attributes that Expand Appearance expands (effects, several fills
/// or strokes, a fill or stroke with its own opacity, blend mode or effects, a brush)? Object ›
/// Expand… is dimmed in the menus for them until Expand Appearance has turned them into plain art
/// (#3089); `object.expand` itself still bakes them.
pub fn has_appearance(s: &Session) -> bool {
    let (Ok(st), Ok(roots)) = (s.doc(), selected_roots(s)) else { return false };
    // A dimension selected with the art it measures is left as it is.
    let kept = super::dimension::with_their_art(&st.doc, &roots);
    roots.iter().any(|r| super::effectcmd::expandable_at(&st.doc, *r, &kept))
}

/// The error when `object.expand` changes nothing and left nothing as it was because of a stroke, a
/// pattern or a geometry effect.
pub const NOTHING_TO_EXPAND: &str = "Expand: nothing to expand";

/// Why `object.expand` refuses the selection whatever its art holds: an object of a dynamic symbol instance's art is
/// selected on its own ([`super::brushsym::part_only`]). The whole instance selected is not refused. Object › Expand…
/// is dimmed in the menus with this reason, ahead of [`has_expandable`], which reads nothing for such a selection.
pub fn selection_refused(s: &Session) -> Option<String> {
    super::edit::no_symbol_part(s).err()
}

/// Has the selection something that one of Expand's options (Object, Fill, Stroke) expands, as
/// `object.expand.info` reports it? Object › Expand… is dimmed in the menus when it has nothing,
/// and `object.expand` then fails with [`NOTHING_TO_EXPAND`].
pub fn has_expandable(s: &Session) -> bool {
    let (Ok(st), Ok(roots)) = (s.doc(), selected_roots(s)) else { return false };
    let e = Expandable::of(&super::dimension::without_kept(&st.doc, &roots), &roots);
    e.object() || e.fill || e.stroke
}

/// Every placed document in `roots` of `d` (at any depth) replaced by an editable copy of the art it
/// shows, keeping its id and place; the resources the art uses join `d` (a name `d` uses for
/// something else gets a free variant). A blend that holds one becomes a group of its steps first, so
/// the steps between placed documents are placed as the canvas draws them. Adds the ids of those
/// groups to `expanded_blends`. The objects of the blends and the copies of placed documents in
/// all groups in `expanded_blends` are taken from `left` ([`super::live::expand_blends`]). The
/// limits on fitting the symbols of a file are for all the calls with `passes` together. When
/// `passes` discards paint, a painted group around a placed document, in the steps too, is an error.
/// Otherwise such paint in the steps becomes art, and the blends and placed documents that `passes`
/// keeps stay as they are, with those in the steps that have to ([`own_paint::before_placed`]).
/// Returns the symbol instances in the blends this call expands, which stay instances as those
/// of other blends do.
pub(crate) fn expand_placed_under(
    d: &mut Document,
    roots: &[NodeId],
    left: &mut usize,
    expanded_blends: &mut HashSet<NodeId>,
    passes: &mut Passes,
) -> Result<HashSet<NodeId>> {
    let placed_in = |n: &Node| ids_in(n, own_paint::is_placed);
    let kept = (!passes.discard_paint).then_some(&passes.kept);
    let blends = super::live::expand_blends(d, roots, left, kept, |n| !placed_in(n).is_empty())?;
    expanded_blends.extend(blends.iter().copied());
    if !blends.is_empty() {
        // The next lookup caches the places of all the steps together.
        d.drop_lookup_cache();
        if !passes.discard_paint {
            passes.kept = own_paint::before_placed(d, roots, left)?;
        }
    }
    refuse_painted(passes.discard_paint && paints_around_placed(d, roots))?;
    let in_blends: HashSet<NodeId> = expanded_blends.iter().filter_map(|id| d.node(*id)).flat_map(placed_in).collect();
    let mut ids: Vec<NodeId> = roots.iter().filter_map(|r| d.node(*r)).flat_map(placed_in).collect();
    ids.retain(|id| !passes.kept.contains(id));
    super::place::document::expand_all(d, &ids, passes, C, |id, added| {
        // The placed document and its mask are counted with its blend.
        if in_blends.contains(&id) {
            *left = left.checked_sub(added).ok_or_else(|| EngineError::Other(super::live::TOO_MANY_BLEND_OBJECTS.into()))?;
        }
        Ok(())
    })?;
    let is_instance = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. });
    Ok(blends.iter().filter_map(|id| d.node(*id)).flat_map(|n| ids_in(n, is_instance)).collect())
}

/// The objects in `n`, itself included, that `pick` holds for.
fn ids_in(n: &Node, pick: impl Fn(&Node) -> bool) -> Vec<NodeId> {
    let mut ids = vec![];
    n.walk(&mut |c| {
        if pick(c) {
            ids.push(c.id);
        }
    });
    ids
}

/// Expand Gradient To.
#[derive(Clone, Copy, Debug, PartialEq)]
enum GradientTo {
    Mesh,
    Objects(u32),
}

impl GradientTo {
    fn parse(p: &Value) -> Result<Self> {
        let steps = number_or(p, "steps", DEFAULT_STEPS as f64, C)?.round();
        if !(1.0..=MAX_STEPS as f64).contains(&steps) {
            return Err(bad(C, format!("steps must be 1..{MAX_STEPS}")));
        }
        match text_param(p, "gradient", C)?.unwrap_or("objects") {
            "objects" => Ok(Self::Objects(steps as u32)),
            "mesh" => Ok(Self::Mesh),
            _ => Err(bad(C, "gradient must be \"objects\" or \"mesh\"")),
        }
    }
}

/// What the selection holds for each Expand option.
#[derive(Default)]
struct Expandable {
    text: bool,
    live: bool,
    effects: bool,
    fill: bool,
    /// Gradient fills (the ones Expand Gradient To applies to), a part of `fill`.
    gradient: bool,
    stroke: bool,
    /// An envelope (Object expands it into its distorted content).
    envelope: bool,
    /// Live blends (Object expands them into groups of their steps).
    blends: bool,
    /// Placed documents (Object expands them into the art they show).
    placed: bool,
    /// Repeats (Object expands them into groups of their instances).
    repeats: bool,
    /// Intertwine groups (Object expands them into groups of what they draw).
    intertwines: bool,
    /// Gradient meshes (Object expands them into groups of flat-colored pieces).
    meshes: bool,
    /// Symbol instances (Object expands them into their art, as Break Link to Symbol does).
    symbols: bool,
    /// Fill, stroke and gradient that only the art of those symbol instances holds, or a group's own
    /// paint around an object that Object expands ([`Self::add_group_paint`]): Fill and Stroke reach
    /// them only with Object on.
    symbol_art: [bool; 3],
}

impl Expandable {
    fn of(d: &Document, roots: &[NodeId]) -> Self {
        let mut e = Self::default();
        for n in roots.iter().filter_map(|r| d.node(*r)) {
            e.add(d, n);
            e.effects |= super::effectcmd::clipping_expandable_at(d, n.id);
        }
        let own = [e.fill, e.stroke, e.gradient];
        // The Fill and Stroke options also reach the art of the symbol instances that Object
        // expands: a dynamic instance's art with its own changes, and each other symbol's art once.
        let instances = super::brushsym::expandable_instances(d, roots);
        e.symbols = !instances.is_empty();
        let mut seen = std::collections::HashSet::new();
        for inst in instances.iter().filter_map(|id| d.node(*id)) {
            let NodeKind::SymbolInstance { symbol, .. } = &inst.kind else { continue };
            let Some(sym) = d.symbols.iter().find(|s| &s.name == symbol) else { continue };
            let mut a = Self::default();
            if !inst.extras().symbol_overrides.is_empty() {
                a.add(d, &vectorcraft_doc::symbol_overrides::dynamic_art(&sym.art, inst));
            } else if seen.insert(symbol.clone()) {
                a.add(d, &sym.art);
            }
            e.fill |= a.fill;
            e.gradient |= a.gradient;
            e.stroke |= a.stroke;
        }
        e.symbol_art = [e.fill && !own[0], e.stroke && !own[1], e.gradient && !own[2]];
        e
    }

    /// Adds what `n` and the nodes under it hold.
    fn add(&mut self, d: &Document, n: &Node) {
        let e = self;
        n.walk(&mut |c| {
            let shape = matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
            e.text |= matches!(c.kind, NodeKind::Text(_));
            e.live |= matches!(c.kind, NodeKind::Path { live: Some(_), .. }) || c.extras().flare.is_some() || c.extras().generated.is_some();
            e.effects |= !c.appearance.effects.is_empty() || super::effectcmd::clipping_child_expandable(c);
            e.envelope |= matches!(c.kind, NodeKind::Envelope { .. });
            e.blends |= matches!(c.kind, NodeKind::Blend { .. });
            e.placed |= matches!(c.kind, NodeKind::PlacedDocument(_));
            e.repeats |= matches!(c.kind, NodeKind::Repeat(_));
            e.intertwines |= matches!(c.kind, NodeKind::Intertwine { .. });
            e.meshes |= matches!(c.kind, NodeKind::Mesh(_));
            // Type's outlines take its characters' stroke and fill, and a path of its whole outline
            // takes the type object's own fills and strokes (see `type.createOutlines`).
            // Any stroke Outline Stroke outlines, not only the topmost one.
            let own_stroke = c.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st)));
            let own_pattern = c.appearance.items.iter().any(|i| pattern_fill(d, i).is_some());
            let own_gradient = c.appearance.items.iter().any(|i| gradient_fill(i).is_some());
            // Type without an outline (empty, or only spaces) gets no path for its own fills and strokes.
            let whole = match &c.kind {
                NodeKind::Text(t) if own_stroke || own_pattern || own_gradient => text_whole_outline(t),
                _ => None,
            };
            e.stroke |= match &c.kind {
                NodeKind::Text(t) => (own_stroke && whole.is_some()) || t.runs.iter().any(|r| r.style.has_stroke()),
                _ => shape && own_stroke,
            };
            // Once one is found, the next path is not measured.
            e.gradient = e.gradient
                || match &c.kind {
                    NodeKind::Text(t) => {
                        text_gradient_expands(d, t)
                            || (own_gradient && whole.as_ref().is_some_and(|(path, tb)| text_object_gradient_expands(d, c, path, *tb)))
                    }
                    _ => shape && gradient_expands(d, c),
                };
            e.fill |= e.gradient;
            e.fill |= match &c.kind {
                NodeKind::Text(t) => {
                    (own_pattern && whole.is_some())
                        || t.runs.iter().any(|r| matches!(&r.style.fill, Paint::Pattern { pattern, .. } if d.pattern(pattern).is_some()))
                }
                _ => shape && own_pattern,
            };
        });
    }

    /// Adds the fills and strokes that groups have of their own and that Object turns into paths
    /// ([`own_paint::paint_to_art`]). Fill and Stroke reach them only with Object on.
    fn add_group_paint(&mut self, d: &Document, roots: &[NodeId]) {
        for item in own_paint::paint_to_art(d, roots) {
            let gradient = gradient_fill(item).is_some();
            let fill = gradient || pattern_fill(d, item).is_some();
            let stroke = matches!(item, AppearanceItem::Stroke(st) if outlinable(st));
            self.symbol_art[0] |= fill && !self.fill;
            self.symbol_art[1] |= stroke && !self.stroke;
            self.symbol_art[2] |= gradient && !self.gradient;
            self.fill |= fill;
            self.stroke |= stroke;
            self.gradient |= gradient;
        }
    }

    /// Leave out the placed documents, blends, Repeats and Intertwine groups in `kept`. A placed
    /// document in a blend that expands counts, since its steps are looked at again.
    fn leave(&mut self, d: &Document, roots: &[NodeId], kept: &HashSet<NodeId>) {
        let mut left = Self::default();
        for n in roots.iter().filter_map(|id| d.node(*id)) {
            n.walk(&mut |c| match c.kind {
                _ if kept.contains(&c.id) => {}
                NodeKind::PlacedDocument(_) => left.placed = true,
                NodeKind::Blend { .. } => {
                    left.blends = true;
                    left.placed |= !ids_in(c, own_paint::is_placed).is_empty();
                }
                NodeKind::Repeat(_) => left.repeats = true,
                NodeKind::Intertwine { .. } => left.intertwines = true,
                _ => {}
            });
        }
        self.placed &= left.placed;
        self.blends &= left.blends;
        self.repeats &= left.repeats;
        self.intertwines &= left.intertwines;
    }

    fn object(&self) -> bool {
        self.text
            || self.live
            || self.effects
            || self.envelope
            || self.blends
            || self.placed
            || self.repeats
            || self.intertwines
            || self.meshes
            || self.symbols
    }
}

/// The gradient of a visible gradient fill.
fn gradient_fill(i: &AppearanceItem) -> Option<(&FillLayer, &GradientPaint)> {
    match i {
        AppearanceItem::Fill(f) if f.visible => match &f.paint {
            Paint::Gradient(g) => Some((f, g)),
            _ => None,
        },
        _ => None,
    }
}

/// Whether path `l` has a gradient fill that Fill expands ([`expand_fills`]): one that repeats or
/// reflects stays a gradient when its box needs more runs than are written ([`padded_on`]). For a
/// path that live-effect plug-ins paint, whether a piece of the art they paint has one
/// ([`expand_pieces`]).
fn gradient_expands(d: &Document, l: &Node) -> bool {
    if !l.appearance.items.iter().any(|i| gradient_fill(i).is_some()) {
        return false;
    }
    if !vectorcraft_render::effects::has_painted_effects(l) {
        return piece_gradient_expands(d, l);
    }
    let Some(art) = vectorcraft_render::effects::reshape(Some(d), l, None) else { return false };
    let mut any = false;
    art.walk(&mut |c| {
        any = any
            || (matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                && !c.is_ruler_guide()
                && c.appearance.items.iter().any(|i| gradient_fill(i).is_some())
                && piece_gradient_expands(d, c));
    });
    any
}

/// Whether type `t` has a gradient fill that Fill expands once Object has outlined it: one of the
/// paths `type.createOutlines` makes of its glyphs, ruby glyphs and underline and strikethrough
/// bars, each painted as its run with its unplaced gradients fitted to the layout's bounds, or the
/// path filled with its run's stroke under a transform that is not a similarity, has one
/// ([`gradient_expands`] on that path). Inline graphics and color glyphs become other art. Leaves
/// the document as it is and stops at the first such path.
fn text_gradient_expands(d: &Document, t: &TextObject) -> bool {
    let gradient =
        |st: &vectorcraft_doc::CharStyle| matches!(st.fill, Paint::Gradient(_)) || (st.has_stroke() && matches!(st.stroke, Paint::Gradient(_)));
    if !t.runs.iter().any(|r| gradient(&r.style)) {
        return false;
    }
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let first = t.first_style();
    let expands = |run: usize, outline: &BezPath| {
        let style = t.runs.get(run).map_or(&first, |r| &r.style);
        if !gradient(style) {
            return false;
        }
        let path = PathData::from_bezpath(outline);
        if path.is_empty() {
            return false;
        }
        let mut piece = Node::path(NodeId(u64::MAX), path, Appearance::default());
        let stroke = vectorcraft_render::effects::paint_type_piece(&mut piece, style, lay.bounds, t.xf);
        gradient_expands(d, &piece) || stroke.is_some_and(|s| gradient_expands(d, &s))
    };
    let inline = |gi: usize| lay.inlines.iter().find(|i| i.glyph == gi).is_some_and(|i| t.runs.get(i.run).is_some_and(|r| r.inline.is_some()));
    lay.glyphs.iter().enumerate().any(|(gi, g)| !inline(gi) && g.image.is_none() && g.colour.is_none() && expands(g.run, &g.outline))
        || lay.ruby.iter().any(|g| expands(g.run, &g.outline))
        || vectorcraft_text::decorations(&lay, vectorcraft_text::FontDb::global(), t).iter().any(|(run, bar)| expands(*run, bar))
}

/// The path of type `t`'s whole outline in the document (glyphs, ruby glyphs and underline and
/// strikethrough bars), which `type.createOutlines` paints with the type object's own fills and
/// strokes, and the layout's bounds there; `None` when the type has no outline.
fn text_whole_outline(t: &TextObject) -> Option<(PathData, Rect)> {
    let db = vectorcraft_text::FontDb::global();
    let lay = vectorcraft_text::layout(db, t);
    let mut all = BezPath::new();
    for g in lay.glyphs.iter().chain(&lay.ruby) {
        all.extend(g.outline.iter());
    }
    for (_, bar) in vectorcraft_text::decorations(&lay, db, t) {
        all.extend(bar.iter());
    }
    let path = PathData::from_bezpath(&all).transformed(t.xf);
    (!path.is_empty()).then(|| (path, t.xf.transform_rect_bbox(lay.bounds)))
}

/// Whether type node `n` has a gradient fill of its own (not its characters') that Fill expands
/// once Object has outlined it: [`gradient_expands`] on `path`, the type's whole outline
/// ([`text_whole_outline`]), with its unplaced gradients fixed to `tb`, the layout's bounds in the
/// document. Leaves the document as it is.
fn text_object_gradient_expands(d: &Document, n: &Node, path: &PathData, tb: Rect) -> bool {
    let mut appearance = Appearance { items: n.appearance.items.clone(), ..Default::default() };
    appearance.pin_gradients(tb);
    gradient_expands(d, &Node::path(NodeId(u64::MAX), path.clone(), appearance))
}

/// [`gradient_expands`] for a path that no live-effect plug-in paints ([`expand_piece_fills`]).
fn piece_gradient_expands(d: &Document, l: &Node) -> bool {
    if !l.appearance.items.iter().filter_map(gradient_fill).any(|(_, g)| g.gradient.is_spread()) {
        return l.appearance.items.iter().any(|i| gradient_fill(i).is_some());
    }
    let reshaped = reshaped(d, l);
    let l = reshaped.as_ref().unwrap_or(l);
    let Some((path, _)) = node_path(l) else { return false };
    let Some(bounds) = path.bounds() else { return false };
    l.appearance.items.iter().filter(|i| gradient_fill(i).is_some()).any(|item| {
        fill_shape(d, l, item, &path, bounds).is_some_and(|(_, _, b, moved)| gradient_fill(&moved).is_some_and(|(_, g)| padded_on(g, b).is_some()))
    })
}

/// The definition and placement of a visible pattern fill whose pattern `d` defines.
fn pattern_fill<'a, 'd>(d: &'d Document, i: &'a AppearanceItem) -> Option<(&'a FillLayer, &'d PatternDef, Affine)> {
    match i {
        AppearanceItem::Fill(f) if f.visible => match &f.paint {
            Paint::Pattern { pattern, xf } => Some((f, d.pattern(pattern)?, *xf)),
            _ => None,
        },
        _ => None,
    }
}

/// What [`expand_painting`] runs on a selected object of the document that holds a group with fills or
/// strokes of its own.
pub(crate) type PaintGroups<'a> = dyn FnMut(&mut Document, NodeId) -> Result<()> + 'a;

fn expand(s: &mut Session, p: &Value) -> Result<Value> {
    expand_with(s, p, None)
}

/// Object › Expand that lets `paint` make art of the fills and strokes that groups have of their own.
/// It runs each time placed documents, symbol instances, Intertwine groups, blends and repeats have
/// become the art they show, while the members of the groups in that art are still live: those fills
/// and strokes paint the shapes of the members, and neither the outlines of their strokes nor the art
/// of symbol instances. Expansion fails if replacing a symbol instance or placed document changes
/// what a group paints. Blends become steps while their keys are still live. Live objects discard
/// their own unused paint only when their effects cannot read it.
pub(crate) fn expand_painting(s: &mut Session, p: &Value, paint: &mut PaintGroups<'_>) -> Result<Value> {
    expand_with(s, p, Some(paint))
}

/// Does `n` hold, in groups and layers without effects, one with fills or strokes of its own or a
/// compound shape? Clipping paths and masks are left out.
fn holds_group_paint(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        && n.appearance.effects.is_empty()
        && (n.is_compound_shape()
            || n.appearance.items.iter().any(vectorcraft_render::effects::paints)
            || n.children().into_iter().flatten().skip(usize::from(n.clips())).any(|c| holds_group_paint(c)))
}

/// Is `n` a group or layer whose own fills or strokes paint its members? Those of other objects, such
/// as a Repeat, do not.
fn paints_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && n.appearance.items.iter().any(vectorcraft_render::effects::paints)
}

/// Collect IDs of Intertwine groups and Repeats with unused paint outside Blends, each with whether
/// it is drawn. `shown`: what holds `n` is.
fn unused_paint_ids(n: &Node, shown: bool, ids: &mut Vec<(NodeId, bool)>) {
    let shown = shown && n.visible;
    if matches!(n.kind, NodeKind::Intertwine { .. } | NodeKind::Repeat(_))
        && (!n.appearance.items.is_empty() || n.appearance.contents_index.is_some())
    {
        ids.push((n.id, shown));
    }
    if !matches!(n.kind, NodeKind::Blend { .. }) {
        for child in n.children().into_iter().flatten() {
            unused_paint_ids(child, shown, ids);
        }
    }
}

/// Discard unused paint before conversion to groups. Blends and placed documents discard it
/// during expansion. Blend keys keep their paint for interpolation.
fn discard_unused_paint(s: &mut Session, roots: &[NodeId], painting: bool) -> Result<()> {
    if !painting {
        return Ok(());
    }
    let doc = &s.doc()?.doc;
    let mut ids = vec![];
    for n in roots.iter().filter_map(|id| doc.node(*id)) {
        unused_paint_ids(n, true, &mut ids);
    }
    if ids.is_empty() {
        return Ok(());
    }
    s.edit("Expand", |d, _| {
        for (id, shown) in ids {
            let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
            if shown {
                discard_own_paint(n)?;
            } else {
                clear_own_paint(n);
            }
        }
        Ok(())
    })
}

/// Run `paint`, if any, on the selected objects that hold a group for it ([`holds_group_paint`]), and
/// look again at what the selection holds, `e`.
fn paint_selected(s: &mut Session, paint: Option<&mut PaintGroups<'_>>, e: &mut Expandable) -> Result<()> {
    let Some(paint) = paint else { return Ok(()) };
    let mut roots = selected_roots(s)?;
    discard_unused_paint(s, &roots, true)?;
    let doc = &s.doc()?.doc;
    roots.retain(|id| doc.node(*id).is_some_and(holds_group_paint));
    if roots.is_empty() {
        return Ok(());
    }
    s.edit("Expand", |d, _| roots.iter().try_for_each(|id| paint(d, *id)))?;
    *e = Expandable::of(&s.doc()?.doc, &selected_roots(s)?);
    Ok(())
}

/// [`expand_placed_under`] for the selection, after which `paint`, if any, runs and `e` holds what the
/// selection holds. `kept` gets the placed documents and blends that stay as they are.
fn expand_selected_placed(
    s: &mut Session,
    paint: Option<&mut PaintGroups<'_>>,
    e: &mut Expandable,
    left: &mut usize,
    expanded_blends: &mut HashSet<NodeId>,
    passes: &mut Passes,
    kept: &mut Kept,
) -> Result<HashSet<NodeId>> {
    kept.before(s, Step::PlacedDocuments, e)?;
    if !e.placed {
        return Ok(HashSet::new());
    }
    passes.kept.clone_from(&kept.now);
    let roots = selected_roots(s)?;
    let in_blends = s.edit("Expand", |d, _| expand_placed_under(d, &roots, left, expanded_blends, passes))?;
    kept.note(&passes.kept);
    paint_selected(s, paint, e)?;
    *e = Expandable::of(&s.doc()?.doc, &selected_roots(s)?);
    Ok(in_blends)
}

/// When there is `paint`, or a blend in the selection has keys that can't expand before it does
/// ([`Kept::in_blend_keys`]), make groups of the steps of every blend in the selection, whose keys are
/// still live, and run `paint` on the groups in the steps. Adds the ids of the blends to
/// `expanded_blends`, and takes the objects from `left`, as [`expand_placed_under`] does. Looks again at
/// what the selection holds, `e`, and at what stays as it is, `kept`.
fn blends_to_painted_steps(
    s: &mut Session,
    paint: Option<&mut PaintGroups<'_>>,
    e: &mut Expandable,
    left: &mut usize,
    expanded_blends: &mut HashSet<NodeId>,
    kept: &mut Kept,
) -> Result<()> {
    kept.before(s, Step::LiveObjects, e)?;
    let roots = selected_roots(s)?;
    if !e.blends || (paint.is_none() && !kept.in_blend_keys(&s.doc()?.doc, &roots)) {
        return Ok(());
    }
    s.edit("Expand", |d, _| {
        expanded_blends.extend(super::live::expand_blends(d, &roots, left, kept.listed(), |_| true)?);
        Ok(())
    })?;
    *e = Expandable::of(&s.doc()?.doc, &selected_roots(s)?);
    kept.before(s, Step::LiveObjects, e)?;
    paint_selected(s, paint, e)
}

/// Expand Repeats in the selection and record the copies that stay live and the instances that
/// stay linked. In Object › Expand, the copies' group paint can add strokes and fills to expand.
fn expand_selected_repeats(
    s: &mut Session,
    painting: bool,
    e: &mut Expandable,
    stays: &mut Kept,
    arrivals: &mut Vec<Arrivals>,
) -> Result<Vec<NodeId>> {
    let roots = selected_roots(s)?;
    let d = &s.doc()?.doc;
    refuse_painted(painting && paints_around_samples(d, &roots))?;
    refuse_painted(painting && paints_effects_under(d, &roots))?;
    arrivals.push(Arrivals::instances_in_repeats(d, &roots));
    let mut kept_copies = stays.now.clone();
    let linked = s.edit_with_placed_backdrops("Expand", |d, _, placed| {
        super::patterncmds::expand_repeats(d, &roots, placed, (!painting).then_some(&mut kept_copies))
    })?;
    stays.note(&kept_copies);
    if !painting {
        let d = &s.doc()?.doc;
        *e = Expandable::of(d, &roots);
        e.leave(d, &roots, &kept_copies);
    }
    Ok(linked)
}

/// Is `spec` a Repeater that clips its copies to its boundary?
fn is_clipped_repeater(spec: &RepeatSpec) -> bool {
    matches!(&spec.kind, RepeatKind::Repeater(grid) if grid.clipped)
}

/// Is an object in `n` that `pick` holds for among the members whose shapes a group's own fills and
/// strokes paint? `painted`: a group around `n` has some. Clipping boundaries shield their contents
/// from ancestor paint. Hidden art is skipped.
fn in_group_paint(n: &Node, painted: bool, pick: &impl Fn(&Node) -> bool) -> bool {
    if !n.visible {
        return false;
    }
    if pick(n) {
        return painted;
    }
    let painted = (painted || paints_members(n)) && !matches!(&n.kind, NodeKind::Repeat(spec) if is_clipped_repeater(spec));
    let clips = n.clips();
    n.children().into_iter().flatten().enumerate().any(|(i, c)| in_group_paint(c, painted && !(clips && i > 0), pick))
}

/// Whether, in or at `n`, a group with fills or strokes of its own paints a live object in which another
/// live object has an effect that is not a raster one. The group paints what that effect makes while both
/// are live, and the shapes without it once Expand makes a group of one of them
/// ([`vectorcraft_render::effects::member_shapes`]). `painted` is as in [`in_group_paint`].
pub(super) fn paints_around_effects(n: &Node, painted: bool) -> bool {
    if !n.visible {
        return false;
    }
    let clipped = matches!(&n.kind, NodeKind::Repeat(spec) if is_clipped_repeater(spec));
    if painted && is_live(n) && !clipped {
        return n.children().into_iter().flatten().any(|c| holds_live_effect(c));
    }
    // A compound shape becomes the area of the same shapes.
    let painted = !clipped && (painted || paints_members(n) || n.is_compound_shape());
    let clips = n.clips();
    n.children().into_iter().flatten().enumerate().any(|(i, c)| paints_around_effects(c, painted && !(clips && i > 0)))
}

/// Has a live object that `n` shows, itself included, a visible effect that is not a raster one?
fn holds_live_effect(n: &Node) -> bool {
    if !n.visible {
        return false;
    }
    let shapes = |e: &vectorcraft_doc::Effect| e.visible && !vectorcraft_render::effects::is_raster(&e.id);
    (is_live(n) && n.appearance.effects.iter().any(shapes)) || n.children().into_iter().flatten().any(|c| holds_live_effect(c))
}

/// Whether [`paints_around_effects`] holds for one of `roots`.
pub(super) fn paints_effects_under(d: &Document, roots: &[NodeId]) -> bool {
    roots.iter().filter_map(|id| d.node(*id)).any(|n| paints_around_effects(n, false))
}

/// Refuse clipboard expansion when retained fills or strokes would paint different shapes in a group.
pub(super) fn refuse_painted(painted: bool) -> Result<()> {
    if painted {
        return Err(EngineError::Other("Expand: a group's own fill or stroke would paint other shapes".into()));
    }
    Ok(())
}

/// Clears the paint rows and the contents position of `n`.
pub(super) fn clear_own_paint(n: &mut Node) {
    n.appearance.items.clear();
    n.appearance.contents_index = None;
}

/// Has `n` own fills or strokes, and an effect that its group keeps and that can read them: Outline
/// Stroke, which reads a stroke, or a live-effect plug-in, which can read each? On a live object such an
/// effect reads those of the paths it draws, but in the faces of a 3D effect those of the object
/// ([`reads_own_paint`]).
fn may_read_own_paint(n: &Node) -> bool {
    if n.appearance.items.is_empty() {
        return false;
    }
    let strokes = n.appearance.stroke().is_some();
    let reads = |id: &str| (strokes && id == "path.outlineStroke") || vectorcraft_plugins::effect::installed(id).is_some();
    n.effects_as_group().iter().any(|e| e.visible && reads(&e.id))
}

/// [`clear_own_paint`] for an object that does not draw its own paint. Clipboard expansion falls back
/// to an image when the object is visible and an effect can read that paint ([`may_read_own_paint`]).
pub(super) fn discard_own_paint(n: &mut Node) -> Result<()> {
    refuse_painted(n.visible && may_read_own_paint(n))?;
    clear_own_paint(n);
    Ok(())
}

/// Do the own fills or strokes of `n`, a live object of `d`, shape faces that a 3D effect on it or
/// around it builds? The effects before the 3D effect read them there, and a group with the same fills
/// and strokes in place of `n` does not draw them.
pub(super) fn reads_own_paint(d: &Document, n: &Node) -> bool {
    use vectorcraft_render::effects::{builds_faces, in_faces};
    may_read_own_paint(n) && (builds_faces(d, n) || in_faces(d, n.id))
}

/// [`clear_own_paint`] for `n`, a blend or Intertwine group of `d` about to become a group, which would
/// paint its members, unless the faces of a 3D effect follow that paint ([`reads_own_paint`]).
pub(super) fn drop_unused_paint(d: &Document, n: &mut Node) {
    if !reads_own_paint(d, n) {
        clear_own_paint(n);
    }
}

/// Whether a group under `roots` that still has its own fills or strokes holds a placed document.
fn paints_around_placed(d: &Document, roots: &[NodeId]) -> bool {
    let pick = |c: &Node| matches!(c.kind, NodeKind::PlacedDocument(_));
    roots.iter().filter_map(|id| d.node(*id)).any(|n| in_group_paint(n, false, &pick))
}

/// Whether a group under `roots` that still has its own fills or strokes holds a symbol instance that
/// Expand replaces with its art: all of [`super::brushsym::expandable_instances`] but those in `kept`.
fn paints_around_instances(d: &Document, roots: &[NodeId], kept: &HashSet<NodeId>) -> bool {
    let ids: HashSet<NodeId> = super::brushsym::expandable_instances(d, roots).into_iter().filter(|id| !kept.contains(id)).collect();
    roots.iter().filter_map(|id| d.node(*id)).any(|n| in_group_paint(n, false, &|c: &Node| ids.contains(&c.id)))
}

/// Whether a group that still has its own fills or strokes holds a symbol instance that a Repeat under
/// `roots` may replace with its art, which it does to give the copies sampled colors. The group can be
/// in the art of such an instance. Also true when there is too much art to look through.
pub(super) fn paints_around_samples(d: &Document, roots: &[NodeId]) -> bool {
    let mut check = SampledPaint { doc: d, checked: HashSet::new(), active: HashSet::new(), left: super::brushsym::MAX_EXPAND_NODES as u64 };
    roots.iter().filter_map(|id| d.node(*id)).any(|n| {
        let scope = SampleScope { clip: InstanceClip::of(d, n.id), ..SampleScope::default() };
        check.in_art(n, n.visible, scope, 0)
    })
}

/// Where an object that [`SampledPaint`] looks at is.
#[derive(Clone, Copy, Default)]
struct SampleScope {
    clip: InstanceClip,
    /// In a group whose own fills or strokes paint it.
    painted: bool,
    /// Inside a Repeat, whether one around the object samples colors.
    repeat: Option<bool>,
}

/// Tracks the scan budget, checked definitions by clipping context, and the current symbol path.
struct SampledPaint<'d> {
    doc: &'d Document,
    checked: HashSet<(&'d str, InstanceClip)>,
    active: HashSet<&'d str>,
    left: u64,
}

impl<'d> SampledPaint<'d> {
    /// Take room for `nodes` objects from the budget. Returns whether none is left.
    fn exhausted_by(&mut self, nodes: u64) -> bool {
        self.left = self.left.saturating_sub(nodes);
        self.left == 0
    }

    /// Whether a group with fills or strokes of its own, in or around `n`, holds an instance that becomes
    /// its art. `visible`: `n` is drawn. `depth` counts from the outer Repeat and is at most the depth
    /// that Expand counts, which fails past the same limit.
    fn in_art(&mut self, n: &Node, visible: bool, scope: SampleScope, depth: usize) -> bool {
        if self.exhausted_by(1) {
            return true;
        }
        if !visible {
            return false;
        }
        if depth >= vectorcraft_doc::depth::MAX_DEPTH {
            return true;
        }
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                let doc = self.doc;
                !scope.clip.adds_nothing
                    && scope.repeat.is_some_and(|samples| super::brushsym::sampling_makes_art(n, samples))
                    && doc.symbol(symbol).is_some_and(|def| scope.painted || self.in_symbol(def, n, scope.clip, depth + 1))
            }
            NodeKind::Repeat(spec) => {
                let clipped = is_clipped_repeater(spec);
                let copies = SampleScope {
                    clip: if clipped { scope.clip.clipped_child(1) } else { scope.clip },
                    painted: scope.painted && !clipped,
                    repeat: Some(scope.repeat == Some(true) || spec.samples_colors()),
                };
                spec.drawn_art(Some(self.doc)).iter().any(|c| self.in_art(c, c.visible, copies, depth + 1))
            }
            _ => {
                let painted = scope.painted || paints_members(n);
                let clips = n.clips();
                let mut members = n.children().into_iter().flatten().enumerate();
                let child_depth = depth + usize::from(scope.repeat.is_some());
                members.any(|(i, c)| {
                    let child = SampleScope { clip: scope.clip.child(n, i), painted: painted && !(clips && i > 0), ..scope };
                    self.in_art(c, c.visible, child, child_depth)
                })
            }
        }
    }

    /// Checks the symbol art with a visible root and refuses cycles.
    fn in_symbol(&mut self, def: &'d Symbol, inst: &Node, clip: InstanceClip, depth: usize) -> bool {
        let name = def.name.as_str();
        if depth >= vectorcraft_doc::depth::MAX_DEPTH || self.active.contains(name) {
            return true;
        }
        let overrides = !inst.extras().symbol_overrides.is_empty();
        if !overrides && !self.checked.insert((name, clip)) {
            return false;
        }
        if overrides && self.exhausted_by(def.art.count_with_masks() as u64) {
            return true;
        }
        self.active.insert(name);
        let mut art = if overrides { vectorcraft_doc::symbol_overrides::instance_art(&def.art, inst) } else { Node::clone(&def.art) };
        art.visible = true;
        let scope = SampleScope { clip, painted: false, repeat: Some(true) };
        // The Repeats in the art become groups with it.
        let painted = paints_around_effects(&art, false) || self.in_art(&art, true, scope, depth);
        self.active.remove(name);
        painted
    }
}

fn expand_with(s: &mut Session, p: &Value, paint: Option<&mut PaintGroups<'_>>) -> Result<Value> {
    with_trim_param(s, p, C, |s| {
        // Inside an interaction the stages record no undo steps, so a failed Expand puts back the
        // document and selection it started from while that interaction is still open, and the
        // interaction's step names its objects as it did before.
        let checkpoint =
            s.active().and_then(|st| st.interaction.as_ref().map(|it| (st.uid, st.doc.clone(), st.selection.clone(), it.suppress_subject)));
        let scope = s.begin_undo_scope();
        let saved = scope.as_ref().and_then(|scope| s.document_mut(scope.uid)).map(|st| {
            let h = &mut st.history;
            // Keep the undo steps until the expansion succeeds. A new step clears redo, whose
            // entries carry their own byte costs.
            (h.redo.clone(), std::mem::replace(&mut h.limit, usize::MAX), std::mem::replace(&mut h.byte_budget, usize::MAX))
        });
        let result = expand_steps(s, p, paint);
        if let Some(scope) = scope {
            if let Some((redo, limit, byte_budget)) = saved
                && let Some(st) = s.document_mut(scope.uid)
            {
                let h = &mut st.history;
                (h.limit, h.byte_budget) = (limit, byte_budget);
                if result.is_err() {
                    h.redo = redo;
                } else {
                    st.trim_history();
                }
            }
            s.end_undo_scope(scope, result.is_err());
        }
        if result.is_err()
            && let Some((uid, doc, selection, suppress_subject)) = checkpoint
            && let Some(st) = s.document_mut(uid)
            && let Some(it) = &mut st.interaction
            && !Arc::ptr_eq(&st.doc, &doc)
        {
            it.suppress_subject = suppress_subject;
            st.doc = doc;
            st.selection = selection;
            st.revision += 1;
            super::globaledit::follow_history(st);
        }
        result
    })
}

fn expand_steps(s: &mut Session, p: &Value, mut paint: Option<&mut PaintGroups<'_>>) -> Result<Value> {
    let object = switch_or(p, "object", true, C)?;
    let fill = switch_or(p, "fill", true, C)?;
    let stroke = switch_or(p, "stroke", true, C)?;
    let to = GradientTo::parse(p)?;
    let from = s.doc()?.history.undo.len();
    // Before anything expands: outlining the art a dimension measures would leave the dimension unlinked.
    let before = s.doc()?.doc.clone();
    let selected = s.doc()?.selection.objects.clone();
    // A dimension selected with the art it measures keeps its own lines and label: it is out of the
    // document while the art expands, so no step below reaches it.
    let roots = selected_roots(s)?;
    discard_unused_paint(s, &roots, paint.is_some())?;
    let mut lifted = vec![];
    if !super::dimension::with_their_art(&before, &roots).is_empty() {
        lifted = s.edit("Expand", |d, _| Ok(super::dimension::lift(d, &roots)))?;
    }
    let kept: Vec<NodeId> = lifted.iter().map(super::dimension::Lifted::id).collect();
    let mut e = Expandable::of(&s.doc()?.doc, &selected_roots(s)?);
    // Placed documents, symbol instances and pattern fills bring art in. What an Intertwine group
    // already holds and can't take is left alone.
    let refused_before = super::intertwine::refused_under(&before, &roots);
    let mut ended = vec![];
    end_dimension_links(s, &mut ended)?;
    let rev0 = s.doc()?.revision;
    // The objects that all the blends may still make.
    let mut left = vectorcraft_doc::live::MAX_GENERATED;
    // Placed documents, and the blends that hold them, first: their art (type, strokes, gradients)
    // expands below.
    let mut in_blends = HashSet::new();
    let mut expanded_blends = HashSet::new();
    let mut passes = Passes::new(paint.is_some());
    // What stays as it is so that the look of the art does.
    let mut stays = Kept::new(paint.is_none());
    if object && e.placed {
        in_blends = expand_selected_placed(s, paint.as_deref_mut(), &mut e, &mut left, &mut expanded_blends, &mut passes, &mut stays)?;
        let (doc, roots) = (&s.doc()?.doc, selected_roots(s)?);
        e.symbols = super::brushsym::expandable_instances(doc, &roots).iter().any(|id| !in_blends.contains(id));
    }
    // Then the symbol instances, those in the placed documents' art included: their art expands
    // below, and the instances it holds stay instances.
    if object && e.symbols {
        stays.before(s, Step::Instances(&in_blends), &mut e)?;
        let roots = selected_roots(s)?;
        refuse_painted(paint.is_some() && paints_around_instances(&s.doc()?.doc, &roots, &in_blends))?;
        in_blends.extend(&stays.now);
        // An edit that expands no instance (too many objects to make, or all of them stay) is undone,
        // and the instances stay as they are.
        let mut expanded = None;
        let r = s.edit("Expand", |d, _| {
            let any = super::brushsym::expand_instances_under(d, &roots, &in_blends)?;
            expanded = Some(any);
            if any { Ok(()) } else { Err(EngineError::Other("Expand: nothing to expand".into())) }
        });
        if !matches!((&r, expanded), (Err(_), Some(false))) {
            r?;
            paint_selected(s, paint.as_deref_mut(), &mut e)?;
        }
        e = Expandable::of(&s.doc()?.doc, &selected_roots(s)?);
        // The placed documents in the instances' art too.
        if e.placed {
            expand_selected_placed(s, paint.as_deref_mut(), &mut e, &mut left, &mut expanded_blends, &mut passes, &mut stays)?;
        }
    }
    // Before the steps below copy what the groups hold, copies whose ids are new too.
    let mut arrivals = vec![Arrivals::placed(&s.doc()?.doc, &selected_roots(s)?, &refused_before)];
    if object {
        blends_to_painted_steps(s, paint.as_deref_mut(), &mut e, &mut left, &mut expanded_blends, &mut stays)?;
    }
    // Intertwine groups before what they hold: their objects, and the copies of the parts drawn
    // over the others, expand below.
    if object && e.intertwines {
        let roots = selected_roots(s)?;
        refuse_painted(paint.is_some() && paints_effects_under(&s.doc()?.doc, &roots))?;
        s.edit("Expand", |d, _| super::intertwine::expand_intertwines(d, &roots, &stays.now, &expanded_blends, &mut left).map(|_| ()))?;
        stays.before(s, Step::LiveObjects, &mut e)?;
    }
    // The other blends, including blends in generated steps. Other art in their steps expands below.
    if object && e.blends {
        let roots = selected_roots(s)?;
        s.edit("Expand", |d, _| super::live::expand_blends(d, &roots, &mut left, stays.listed(), |_| true))?;
        stays.before(s, Step::LiveObjects, &mut e)?;
    }
    paint_selected(s, paint.as_deref_mut(), &mut e)?;
    // Repeats too: their instances are copies of art that expands below.
    let mut linked = if object && e.repeats { expand_selected_repeats(s, paint.is_some(), &mut e, &mut stays, &mut arrivals)? } else { Vec::new() };
    paint_selected(s, paint, &mut e)?;
    // The dimensions in the art those steps made.
    end_dimension_links(s, &mut ended)?;
    let mut appearance = AppearanceExpansion::NoWarning;
    if object && e.effects {
        // Outline projected type with its own geometry effects before unchecked appearance baking.
        super::typecmd::outline_plane_effects(s)?;
        // The step makes art of the instances with effects, or in perspective, that are left.
        arrivals.push(Arrivals::instances(&s.doc()?.doc, &selected_roots(s)?));
        appearance = AppearanceExpansion::run(s, &mut linked)?;
        // What is left to expand is in the baked art: Expand Appearance leaves strokes strokes
        // (#3089), a group's own as stroked paths among its members, which Stroke outlines below.
        e = Expandable::of(&s.doc()?.doc, &selected_roots(s)?);
    }
    if object && e.envelope {
        let roots = selected_roots(s)?;
        let result = s.edit("Expand", |d, _| {
            for r in &roots {
                super::live::expand_envelopes_under(d, *r)?;
            }
            Ok(())
        });
        // Expand Appearance's error for the same reason names the step that stopped first.
        let same_reason = match (&appearance, &result) {
            (AppearanceExpansion::Skipped { warning, .. }, Err(EngineError::Other(message))) => {
                (*warning == STROKES_LEFT && message == super::live::ENVELOPE_STROKE_TOO_COMPLEX)
                    || (*warning == EFFECTS_LEFT && message == super::live::ENVELOPE_EFFECT_INCOMPLETE)
            }
            _ => false,
        };
        if same_reason {
            return Err(appearance.no_change_error(false));
        }
        result?;
    }
    if object && e.live {
        let roots = selected_roots(s)?;
        s.edit("Expand", |d, _| {
            for r in &roots {
                if let Some(n) = d.node_mut(*r) {
                    drop_live(n);
                }
            }
            Ok(())
        })?;
    }
    // Gradient meshes, those in the art the steps above made included. The meshes Fill's Gradient
    // Mesh choice makes below stay meshes. More pieces than `mesh_budget` allows fail Expand as a
    // whole, so the artwork stays as it was.
    let mut expanded_meshes = false;
    if object {
        let meshes = super::live::meshes_under(&s.doc()?.doc, &selected_roots(s)?);
        if !meshes.is_empty() {
            expanded_meshes = s.edit("Expand", |d, _| {
                let limit = super::live::mesh_budget(d);
                super::live::expand_meshes(d, &meshes, limit).map(|count| count != 0)
            })?;
        }
    }
    if object
        && e.text
        && let Err(error) = run_raw(s, "type.createOutlines", &json!({}))
        && super::typecmd::is_incomplete_outline_refusal(&error)
    {
        return Err(error);
    }
    if stroke
        && e.stroke
        && let Err(e) = run_raw(s, "object.path.outlineStroke", &json!({}))
        && !super::pathops::is_no_stroked_paths(&e)
    {
        return Err(e);
    }
    let mut fills_left = false;
    let mut brought = BTreeSet::new();
    if fill {
        let doc = &s.doc()?.doc;
        let mut contour = false;
        for root in selected_roots(s)?.iter().filter_map(|id| doc.node(*id)) {
            root.walk(&mut |n| {
                contour |= n.appearance.items.iter().any(|i| matches!(gradient_fill(i), Some((_, g)) if g.contour().is_some()));
            });
        }
        if contour {
            return Err(bad(C, "Contour gradients cannot be expanded to vector objects or gradient meshes. Use Rasterize to bake their appearance."));
        }
        let _ = expand_gradient_fills(s, to, &mut fills_left);
        let held = super::intertwine::refused_under(&s.doc()?.doc, &selected_roots(s)?);
        let _ = expand_pattern_fills(s, &mut fills_left);
        brought.extend(super::intertwine::refused_since(&s.doc()?.doc, &selected_roots(s)?, &held));
    }
    let left_live = stays.left(s)?;
    if s.doc()?.revision == rev0 {
        return Err(own_paint::no_change_error(appearance.no_change_error(fills_left), &left_live));
    }
    if !ended.is_empty() || !lifted.is_empty() {
        s.edit("Expand", |d, sel| {
            if !lifted.is_empty() {
                super::dimension::put_back(d, lifted);
                // The dimensions put back follow what Expand made of the art they measure: a
                // dimension whose art no longer fits its link stays where it was, no longer linked.
                super::dimension::refresh(&before, d)?;
                let mut ids = sel.objects.clone();
                let again: Vec<NodeId> = kept.iter().copied().filter(|id| selected.contains(id) && !ids.contains(id)).collect();
                ids.extend(again);
                sel.set(ids);
            }
            // A dimension whose source Expand replaced stays where it was, no longer linked.
            super::dimension::restore_unchanged(&before, d, ended);
            Ok(())
        })?;
        if !kept.is_empty() && s.doc()?.doc.layers == before.layers {
            return Err(own_paint::no_change_error(appearance.no_change_error(fills_left), &left_live));
        }
    }
    if expanded_meshes {
        super::live::check_mesh_document_budget(&s.doc()?.doc)?;
    }
    // Checked last: the Repeats and Intertwine groups in the art of placed documents and instances are
    // plain groups by now, and a graph that a raster effect made an image of is a graph no more.
    let d = &s.doc()?.doc;
    brought.extend(arrivals.iter().flat_map(|a| a.still_refused(d)));
    super::intertwine::check_refused_under(&s.doc()?.doc, &selected_roots(s)?, &refused_before, &brought, C)?;
    squash(s, from, "Expand");
    let state = s.doc()?;
    let mut reply = json!({ "ids": state.selection.objects.iter().map(|i| i.0).collect::<Vec<_>>() });
    let linked = surviving_sampled_symbols(&state.doc, linked);
    super::patterncmds::report_linked_sampled_symbols(&mut reply, &linked);
    appearance.add_warning(&mut reply);
    if fills_left {
        add_fills_warning(&mut reply);
    }
    own_paint::report_left(&mut reply, &left_live);
    Ok(reply)
}

/// The warning for paths that kept their gradient and pattern fills because a geometry effect could
/// not be applied in full.
const FILLS_LEFT: &str = "Expand left some gradient and pattern fills as they were because a geometry effect could not be applied in full";
/// Expand's error when nothing else changes and such a path kept its fills.
const FILLS_INCOMPLETE: &str = "Expand: a geometry effect could not be applied in full";

/// Add [`FILLS_LEFT`] to Expand's `result`, unless Expand Appearance gave the same reason there.
fn add_fills_warning(result: &mut Value) {
    if !result["warning"].as_str().is_some_and(|warning| warning.contains(EFFECTS_LEFT)) {
        add_warnings(result, Vec::new(), Some(FILLS_LEFT));
    }
}

/// Read the separate warnings a step reports, or its single warning.
fn warning_messages(reply: &Value) -> Vec<String> {
    let details: Vec<_> = reply["warningDetails"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    if details.is_empty() { reply["warning"].as_str().map(str::to_owned).into_iter().collect() } else { details }
}

/// Keep Expand's warnings in step order, both joined and separate.
fn add_warnings(reply: &mut Value, mut earlier: Vec<String>, later: Option<&str>) {
    earlier.extend(warning_messages(reply));
    earlier.extend(later.map(str::to_owned));
    if !earlier.is_empty() {
        reply["warning"] = json!(earlier.join("; "));
        reply["warningDetails"] = json!(earlier);
    }
}

/// Drop candidate IDs that later expansion consumed or discarded.
/// The document's node index covers layers and their children. Mask art lives outside it.
fn surviving_sampled_symbols(doc: &Document, mut linked: Vec<NodeId>) -> Vec<NodeId> {
    let mut unindexed: HashSet<_> = linked.iter().copied().filter(|id| doc.node(*id).is_none()).collect();
    let mut in_masks = HashSet::new();
    if !unindexed.is_empty() {
        for layer in &doc.layers {
            layer.walk(&mut |node| {
                if !unindexed.is_empty()
                    && let Some(mask) = &node.extras().mask
                {
                    walk_with_masks(&mask.art, &mut |art| {
                        if matches!(art.kind, NodeKind::SymbolInstance { .. }) && unindexed.remove(&art.id) {
                            in_masks.insert(art.id);
                        }
                    });
                }
            });
        }
    }
    linked.retain(|id| in_masks.contains(id) || doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })));
    linked
}

/// What the Expand Appearance step of Expand reported about art it left as it is.
enum AppearanceExpansion {
    NoWarning,
    /// The step's own warnings.
    Warnings(Vec<String>),
    /// The step left the selection unchanged and reported why.
    Skipped {
        error: EngineError,
        warning: &'static str,
    },
}

impl AppearanceExpansion {
    /// Run the step. Effects that Expand Appearance can't expand are left as they are. `linked`
    /// lists the sampled symbol copies that stay linked, and gets the new ids of their copies.
    fn run(s: &mut Session, linked: &mut Vec<NodeId>) -> Result<Self> {
        match super::effectcmd::expand_appearance_except(s, &json!({}), linked, true) {
            Ok(result) => Ok(Self::Warnings(warning_messages(&result))),
            Err(error) if matches!(&error, EngineError::Other(message) if message == STROKE_TOO_COMPLEX) => {
                Ok(Self::Skipped { error, warning: STROKES_LEFT })
            }
            Err(error) if matches!(&error, EngineError::Other(message) if message == PATTERN_NESTING_LIMIT) => {
                Ok(Self::Skipped { error, warning: PATTERNS_LEFT })
            }
            Err(error) if matches!(&error, EngineError::Other(message) if message == EFFECT_INCOMPLETE) => {
                Ok(Self::Skipped { error, warning: EFFECTS_LEFT })
            }
            Err(error) if matches!(&error, EngineError::Other(message) if message == RASTER_EFFECTS_LEFT) => {
                Ok(Self::Skipped { error, warning: RASTER_EFFECTS_LEFT })
            }
            // Expand still refuses to leave a process color on a grayscale image with transparency.
            Err(e) if super::paint::is_colorize_refusal(&e) => Err(e),
            Err(_) => Ok(Self::NoWarning),
        }
    }

    /// Expand's error when no step changed anything. `fills_left`: a path kept its fills because a
    /// geometry effect could not be applied in full.
    fn no_change_error(self, fills_left: bool) -> EngineError {
        match self {
            Self::Skipped { error, .. } => error,
            _ if fills_left => EngineError::Other(FILLS_INCOMPLETE.into()),
            _ => EngineError::Other(NOTHING_TO_EXPAND.into()),
        }
    }

    /// Add what the step left as it is to Expand's `result`, before a warning `result` holds.
    fn add_warning(self, result: &mut Value) {
        let warnings = match self {
            Self::Warnings(warnings) => warnings,
            Self::Skipped { warning, .. } => vec![warning.to_owned()],
            Self::NoWarning => Vec::new(),
        };
        add_warnings(result, warnings, None);
    }
}

/// Ends the live link of each dimension under or holding the selection, adding it to `ended`.
fn end_dimension_links(s: &mut Session, ended: &mut Vec<EndedLink>) -> Result<()> {
    let roots = selected_roots(s)?;
    if !super::dimension::reached(&s.doc()?.doc, &roots).is_empty() {
        ended.extend(s.edit("Expand", |d, _| Ok(super::dimension::end_links(d, &roots)))?);
    }
    Ok(())
}

/// Makes the live shapes in `n` plain paths, and the flares and generated art objects plain groups
/// of their parts.
fn drop_live(n: &mut Node) {
    if let NodeKind::Path { live, .. } = &mut n.kind {
        *live = None;
    }
    if n.extras().flare.is_some() {
        n.extras_mut().flare = None;
    }
    if n.extras().generated.is_some() {
        n.extras_mut().generated = None;
    }
    if let Some(ch) = n.children_mut() {
        for c in ch.iter_mut() {
            drop_live(Arc::make_mut(c));
        }
    }
}

/// What `expand` makes of a path, or `None`, which keeps the path with its effects, when a geometry
/// effect or the outline of a stroke one makes could not be made in full. `left` is then set if the
/// path has a fill to expand, of its own (`own_fill`) or in what its effects made.
fn with_whole_effects(left: &mut bool, own_fill: bool, expand: impl FnOnce() -> Option<Node>) -> Option<Node> {
    use vectorcraft_render::effects::{try_live_outlines, try_whole_effects};
    let mut expands = own_fill;
    let made = try_live_outlines(|| {
        try_whole_effects(|| {
            let made = expand();
            expands |= made.is_some();
            made
        })
    });
    let Ok(Ok(made)) = made else {
        *left |= expands;
        return None;
    };
    made
}

/// Replace every gradient fill of the selected paths by art (see [`expand_fills`]). A path whose
/// geometry effects could not be applied in full stays as it is, and `left` is set.
fn expand_gradient_fills(s: &mut Session, to: GradientTo, left: &mut bool) -> Result<()> {
    let roots = selected_roots(s)?;
    s.edit("Expand", |d, sel| {
        let (mut ids, mut changed) = (vec![], 0);
        for r in &roots {
            let (id, n) = replace_leaves(d, *r, |d, l| {
                let own_fill = l.appearance.items.iter().any(|i| gradient_fill(i).is_some());
                Ok(with_whole_effects(left, own_fill, || expand_fills(d, l, to)))
            })?;
            ids.push(id);
            changed += n;
        }
        if changed == 0 {
            return Err(EngineError::Other("Expand: no gradient fills".into()));
        }
        sel.set(ids);
        Ok(())
    })
}

/// Path `l` with each gradient fill turned into art, in appearance order: the other items stay
/// on plain copies of the path. The path's geometry effects ([`reshaped`]) and each fill's own
/// ([`fill_shape`]) shape the outline the art fills first, as on the canvas. `None` when no
/// gradient fill can be expanded. A path that live-effect plug-ins paint is expanded piece by piece
/// ([`expand_pieces`]).
fn expand_fills(d: &mut Document, l: &Node, to: GradientTo) -> Option<Node> {
    if vectorcraft_render::effects::has_painted_effects(l) {
        return expand_pieces(d, l, usize::MAX, |d, piece, _| expand_piece_fills(d, piece, to));
    }
    expand_piece_fills(d, l, to)
}

/// [`expand_fills`] of a path with no live-effect plug-in that paints what it returns.
fn expand_piece_fills(d: &mut Document, l: &Node, to: GradientTo) -> Option<Node> {
    if !matches!(l.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || !l.appearance.items.iter().any(|i| gradient_fill(i).is_some()) {
        return None;
    }
    let reshaped = reshaped(d, l);
    let l = reshaped.as_ref().unwrap_or(l);
    let (path, _) = node_path(l)?;
    let bounds = path.bounds()?;
    let mut parts = vec![];
    let mut rest = vec![];
    let mut expanded = false;
    for item in &l.appearance.items {
        // Items that paint nothing go; a gradient that can't be expanded stays.
        let art = gradient_fill(item).and_then(|_| {
            let (fl, path, bounds, moved) = fill_shape(d, l, item, &path, bounds)?;
            let (f, g) = gradient_fill(&moved)?;
            gradient_art(d, &fl, &path, bounds, f, g, to)
        });
        let Some(art) = art else {
            if item.visible() && !item.paint().is_none() {
                rest.push(item.clone());
            }
            continue;
        };
        if !rest.is_empty() {
            parts.push(unexpanded_copy(d, l, std::mem::take(&mut rest)));
        }
        parts.push(art);
        expanded = true;
    }
    if !expanded {
        return None;
    }
    if !rest.is_empty() {
        parts.push(unexpanded_copy(d, l, rest));
    }
    assemble(d, l, parts)
}

/// Gradient fill `f` (gradient `g`) of path `l` (outline `path`, box `bounds`) as art, with the
/// fill's opacity, blend mode and effects other than geometry effects ([`fill_effects`]).
fn gradient_art(d: &mut Document, l: &Node, path: &PathData, bounds: Rect, f: &FillLayer, g: &GradientPaint, to: GradientTo) -> Option<Node> {
    let content = if g.gradient.kind == GradientKind::Freeform {
        let m = GradientMesh::for_path_with(path, FREEFORM_MESH, FREEFORM_MESH, &*gradient_sampler(g, bounds, d))?;
        vec![Node::new(d.alloc_id(), NodeKind::Mesh(m))]
    } else {
        // A gradient that repeats or reflects expands as its stops repeated over the box (and
        // stays a gradient when the box needs more runs than are written).
        let (g, runs) = padded_on(g, bounds)?;
        let g = &*g;
        let frame = Frame::new(g, bounds);
        let mixed = as_drawn(&g.gradient, d);
        match to {
            GradientTo::Mesh => vec![Node::new(d.alloc_id(), NodeKind::Mesh(frame.mesh(&mixed)))],
            GradientTo::Objects(n) => frame
                .pieces(&mixed, n as usize, runs)
                .into_iter()
                .map(|(shape, (color, opacity))| {
                    let fill = FillLayer { opacity, overprint: f.overprint, ..FillLayer::new(Paint::solid(color)) };
                    Node::path(d.alloc_id(), shape, Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() })
                })
                .collect(),
        }
    };
    // A freeform mesh takes the object's outline: only holes need the object to clip it.
    let art = if g.gradient.kind == GradientKind::Freeform && path.subpaths.len() == 1 {
        content.into_iter().next()?
    } else {
        let mut clip = styled_copy(d, l, vec![]);
        as_clipping_path(&mut clip).ok()?;
        let children = std::iter::once(clip).chain(content).map(Arc::new).collect();
        Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
    };
    let mut art = with_transparency(d, art, f.opacity, f.blend);
    art.appearance.effects = fill_effects(l, f);
    Some(art)
}

/// Path `l`, which live-effect plug-ins paint, as the art the canvas draws
/// ([`reshape`](vectorcraft_render::effects::reshape)) with ids of its own, each piece of the art
/// replaced by what `expand` makes of it (`expand` gets the piece and how many objects it may become;
/// `None` keeps the piece with its own paints). `None` when the art would hold more than `budget`
/// objects or no piece expands.
fn expand_pieces(d: &mut Document, l: &Node, budget: usize, mut expand: impl FnMut(&mut Document, &Node, usize) -> Option<Node>) -> Option<Node> {
    let art = vectorcraft_render::effects::reshape(Some(d), l, None)?;
    let mut art = d.reid(&art);
    art.locked = l.locked;
    let mut left = budget.checked_sub(art.count_with_masks())?;
    let mut expanded = false;
    expand_piece_leaves(d, &mut art, &mut left, &mut expanded, &mut expand);
    expanded.then_some(art)
}

/// Replace each path and compound path under `n` (`n` included) by what `expand` makes of it, in
/// paint order. `left` is how many more objects the art may hold, and `expanded` is set when a path
/// is replaced.
fn expand_piece_leaves(
    d: &mut Document,
    n: &mut Node,
    left: &mut usize,
    expanded: &mut bool,
    expand: &mut impl FnMut(&mut Document, &Node, usize) -> Option<Node>,
) {
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        let room = *left + n.count_with_masks();
        if let Some(new) = expand(d, n, room) {
            *left = room.saturating_sub(new.count_with_masks());
            *n = new;
            *expanded = true;
        }
        return;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| !c.is_ruler_guide()) {
        expand_piece_leaves(d, Arc::make_mut(c), left, expanded, expand);
    }
}

/// Path `l` as the canvas paints its fills and strokes: its visible geometry effects applied to its
/// path (a plain path then), and every geometry effect of its own removed, with each raster effect
/// following the Transform effects after it
/// ([`without_geometry`](vectorcraft_render::effects::without_geometry)) and those of its fills and
/// strokes following its Transform effects
/// ([`follow_items`](vectorcraft_render::effects::follow_items)). `None` when it has no
/// visible geometry effect. The swatches and patterns that live-effect plug-ins painting their
/// pieces name are looked up in `doc`. This merges the pieces of such a plug-in into one path, so a
/// path that one paints goes through [`expand_pieces`] instead.
pub(crate) fn reshaped(doc: &Document, l: &Node) -> Option<Node> {
    use vectorcraft_render::effects::{GeomContext, apply_geometry_carrying, has_geometry, without_geometry};
    if !has_geometry(&l.appearance.effects) {
        return None;
    }
    let (path, _) = node_path(l)?;
    let (g, carry) = apply_geometry_carrying(&l.appearance.effects, &path, path.bounds()?, &GeomContext { doc: Some(doc), ..GeomContext::of(l) });
    let mut m = with_path(l, g);
    // Its gradients move with the outline, as the canvas paints them.
    if carry.moves(&m.appearance) {
        carry.apply(&mut m.appearance);
    }
    // So do the raster effects of it and of its fills and strokes, by the Transform effects that
    // moved it.
    carry.hide_skipped(&mut m.appearance.effects);
    vectorcraft_render::effects::follow_items(&mut m);
    m.appearance.effects = without_geometry(&m.appearance.effects, l.id.0);
    Some(m)
}

/// Path `l` (outline `path`, box `bounds`) as its fill `item` paints it on the canvas, with its
/// outline, box and fill: when the fill has visible geometry effects, `l` with the outline they
/// make of `path` as a plain path, that outline's box, and the fill with its gradient moved along
/// with the outline.
pub(crate) fn fill_shape(
    doc: &Document,
    l: &Node,
    item: &AppearanceItem,
    path: &PathData,
    bounds: Rect,
) -> Option<(Node, PathData, Rect, AppearanceItem)> {
    use vectorcraft_render::effects::{GeomContext, apply_geometry_carrying, has_geometry};
    if !has_geometry(item.effects()) {
        return Some((l.clone(), path.clone(), bounds, item.clone()));
    }
    // In the fill's context, as drawing runs them: a plug-in effect is told which fill it is on.
    let (outline, carry) = apply_geometry_carrying(item.effects(), path, bounds, &GeomContext { doc: Some(doc), ..GeomContext::of(l) }.item(item));
    let b = outline.bounds()?;
    let mut one = Appearance { items: vec![item.clone()], ..Default::default() };
    if carry.moves(&one) {
        carry.apply(&mut one);
    }
    let mut moved = one.items.pop().unwrap_or_else(|| item.clone());
    carry.hide_skipped(moved.effects_mut());
    Some((with_path(l, outline.clone()), outline, b, moved))
}

/// Path or compound path `l` with `path` as its path, a plain path.
fn with_path(l: &Node, path: PathData) -> Node {
    let mut m = l.clone();
    m.kind = match &l.kind {
        NodeKind::Path { rule, clipping, guide, .. } => NodeKind::Path { path, rule: *rule, live: None, clipping: *clipping, guide: *guide },
        NodeKind::Compound { rule, .. } => NodeKind::Path { path, rule: *rule, live: None, clipping: false, guide: false },
        k => k.clone(),
    };
    m.set_clipping_path(l.is_clipping_path());
    m
}

/// Fills and strokes `items` of path `l` that stay beside its expanded fills, on a copy of the path
/// ([`styled_copy`]). When a Transform effect of theirs has Random on, their geometry effects are
/// applied first: the effect takes its shares from the id of `l`, and the copy gets a new one.
/// Strokes stay strokes, those of no weight too: their effects can still draw. The pieces of a path
/// do not knock each other out: Knockout Group acts on a group's members.
fn unexpanded_copy(d: &mut Document, l: &Node, items: Vec<AppearanceItem>) -> Node {
    let random = items.iter().any(|i| i.effects().iter().any(seeded));
    let copy = styled_copy(d, l, items);
    if !random {
        return copy;
    }
    let mut own = copy.clone();
    own.id = l.id;
    match vectorcraft_render::effects::bake_whole_appearance(Some(&*d), &own) {
        Some(baked) => d.reid(&Node { knockout: vectorcraft_doc::Knockout::Off, ..baked }),
        None => copy,
    }
}

/// The effects of fill `f` of path `l` that stay on its expanded art: all but its geometry effects,
/// which shape the outline it paints ([`fill_shape`]), with each raster effect following the
/// Transform effects after it ([`without_geometry`](vectorcraft_render::effects::without_geometry)).
fn fill_effects(l: &Node, f: &FillLayer) -> Vec<vectorcraft_doc::Effect> {
    vectorcraft_render::effects::without_geometry(&f.effects, l.id.0)
}

/// Replace every pattern fill of the selected paths by the tiles it paints (see [`expand_patterns`]).
/// A path whose geometry effects could not be applied in full stays as it is, and `left` is set.
fn expand_pattern_fills(s: &mut Session, left: &mut bool) -> Result<()> {
    let roots = selected_roots(s)?;
    s.edit("Expand", |d, sel| {
        let (mut ids, mut changed) = (vec![], 0);
        for r in &roots {
            let (id, n) = replace_leaves(d, *r, |d, l| {
                let own_fill = l.appearance.items.iter().any(|i| pattern_fill(d, i).is_some());
                Ok(with_whole_effects(left, own_fill, || expand_patterns(d, l)))
            })?;
            ids.push(id);
            changed += n;
        }
        if changed == 0 {
            return Err(EngineError::Other("Expand: nothing to expand".into()));
        }
        sel.set(ids);
        Ok(())
    })
}

/// Expand the pattern fills under `root` that paint a transparent or colorized image into the tiles they paint
/// ([`expand_patterns_where`]), so each tile image becomes an object of its own; the other
/// pattern fills stay. A tile image counts when its key is in `see_through` (it has see-through
/// pixels), when it has a colorize paint that `colorize` counts, or when it, a group
/// in the tile art, the fill, the shape or a group the shape is in has opacity or a blending
/// mode. Blends, envelopes, repeats and Intertwine groups that hold such a fill are expanded
/// first ([`expand_live_with_transparent_image_patterns`]). Hidden shapes and shapes in hidden
/// groups or layers and in template layers stay as they are. A pattern fill in tile art counts
/// too, down to the [`PATTERN_LEVELS`] the canvas draws, and the tile art the expansion makes is
/// expanded again for it. A pattern fill stays, and a live object stays live, when its art would
/// take the expanded art past [`MAX_GENERATED`](vectorcraft_doc::live::MAX_GENERATED) objects.
/// Returns how many objects changed.
pub(crate) fn expand_transparent_image_patterns(
    d: &mut Document,
    root: NodeId,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
) -> Result<usize> {
    expand_transparent_image_patterns_within(d, root, see_through, colorize, vectorcraft_doc::live::MAX_GENERATED)
}

/// [`expand_transparent_image_patterns`] with the expanded art held to `budget` objects.
pub(crate) fn expand_transparent_image_patterns_within(
    d: &mut Document,
    root: NodeId,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    budget: usize,
) -> Result<usize> {
    let mut changed = 0;
    let made = std::cell::Cell::new(0usize);
    // Each pass brings the patterns in the expanded tiles' art up one level.
    for levels in (1..=PATTERN_LEVELS).rev() {
        let live = expand_live_with_transparent_image_patterns(d, root, see_through, colorize, levels, &made, budget)?;
        let (_, n) = replace_leaves(d, root, |d, l| {
            // Past the budget, and for most leaves, which have no pattern fill, skip the ancestry walk.
            if made.get() >= budget || !l.appearance.items.iter().any(|i| pattern_fill(d, i).is_some()) {
                return Ok(None);
            }
            // The expanded art would be shown.
            if !d.ancestry(l.id).unwrap_or_default().iter().filter_map(|a| d.node(*a)).all(drawn) {
                return Ok(None);
            }
            let which = |d: &Document, i: &AppearanceItem| transparent_pattern_paint(d, l, i, see_through, colorize, levels, false);
            let Some(art) = expand_patterns_where(d, l, which, budget - made.get()) else { return Ok(None) };
            // The copies of the shape's other items count too.
            let count = art.count_with_masks();
            if count > budget - made.get() {
                return Ok(None);
            }
            made.set(made.get() + count);
            Ok(Some(art))
        })?;
        if live + n == 0 {
            break;
        }
        changed += live + n;
    }
    Ok(changed)
}

/// How many levels of patterns the canvas draws: a pattern fill in the art of a pattern, and so
/// on, as [`vectorcraft_render`] draws them.
const PATTERN_LEVELS: u32 = 3;

/// Whether a layer of `d` holds a pattern fill that [`expand_transparent_image_patterns`] would
/// expand with `see_through` and `colorize` ([`holds_transparent_image_patterns`]).
pub(crate) fn has_transparent_image_patterns(d: &Document, see_through: &BTreeSet<String>, colorize: &dyn Fn(&Document, &Node) -> bool) -> bool {
    d.layers.iter().any(|l| holds_transparent_image_patterns(d, l, see_through, colorize, false))
}

/// Whether `n`, art of `d`, is or holds a shown path or compound path (in groups, blends,
/// envelopes, repeats and Intertwine groups) with a pattern fill that
/// [`transparent_pattern_paint`] counts. With `painted_clips`, include patterns painted by clipping
/// paths when checking entire groups for flattening. Guides and template layers do not count.
pub(crate) fn holds_transparent_image_patterns(
    d: &Document,
    n: &Node,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    painted_clips: bool,
) -> bool {
    holds_transparent_image_patterns_within(d, n, see_through, colorize, PATTERN_LEVELS, painted_clips, false)
}

/// [`holds_transparent_image_patterns`] counting the patterns in tile art down to `levels`.
fn holds_transparent_image_patterns_within(
    d: &Document,
    n: &Node,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    levels: u32,
    painted_clips: bool,
    clip_child: bool,
) -> bool {
    if !drawn(n) {
        return false;
    }
    match &n.kind {
        NodeKind::Path { guide: true, .. } => false,
        NodeKind::Path { clipping: true, .. } if !painted_clips => false,
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let include_stroke = painted_clips && (clip_child || n.is_clipping_path());
            n.appearance.items.iter().any(|i| transparent_pattern_paint(d, n, i, see_through, colorize, levels, include_stroke))
        }
        _ => n.children().is_some_and(|children| {
            children.iter().enumerate().any(|(index, child)| {
                holds_transparent_image_patterns_within(d, child, see_through, colorize, levels, painted_clips, index == 0 && n.clips())
            })
        }),
    }
}

/// Whether `n` is shown and isn't a template layer.
fn drawn(n: &Node) -> bool {
    n.visible && !matches!(n.kind, NodeKind::Layer { template: true, .. })
}

/// Fresh ids for everything under `n`: copies of the same art share theirs.
fn fresh_ids(d: &mut Document, n: &mut Node) {
    n.remap_blend_child_ids(|n| {
        for c in n.children_mut().into_iter().flatten() {
            let c = Arc::make_mut(c);
            d.set_fresh_id(c);
            fresh_ids(d, c);
        }
    });
}

/// Expand the shown blends, envelopes, repeats and Intertwine groups under `root` that hold a
/// pattern fill [`holds_transparent_image_patterns_within`] counts with `levels` into the art the exporters write for
/// them ([`expand_live_deep`](vectorcraft_render::effects::expand_live_deep), under one budget for
/// everything nested in each), so the shapes they draw are leaves. The objects that art holds count
/// in `made`, and an object whose art would take `made` past `budget` stays live. Returns how many
/// were expanded.
fn expand_live_with_transparent_image_patterns(
    d: &mut Document,
    root: NodeId,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    levels: u32,
    made: &std::cell::Cell<usize>,
    budget: usize,
) -> Result<usize> {
    fn outermost(
        d: &Document,
        n: &Node,
        see_through: &BTreeSet<String>,
        colorize: &dyn Fn(&Document, &Node) -> bool,
        levels: u32,
        out: &mut Vec<NodeId>,
    ) {
        if !drawn(n) {
            return;
        }
        match &n.kind {
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
                if holds_transparent_image_patterns_within(d, n, see_through, colorize, levels, false, false) {
                    out.push(n.id);
                }
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                children.iter().for_each(|c| outermost(d, c, see_through, colorize, levels, out));
            }
            _ => {}
        }
    }
    let mut live = vec![];
    if let Some(n) = d.node(root) {
        outermost(d, n, see_through, colorize, levels, &mut live);
    }
    let mut count = 0;
    for id in &live {
        if made.get() >= budget {
            break;
        }
        let Some(n) = d.node(*id) else { continue };
        // Random Transform effects take their seed from the ids: bake them first ([`bake_seeded`]),
        // and leave the object live when that can't be done.
        let Some(mut g) = bake_seeded(d, &vectorcraft_render::effects::expand_live_deep(Some(d), n)) else { continue };
        // An object whose art would take the expanded art past the budget stays live.
        let size = g.count_with_masks();
        if size > budget - made.get() {
            continue;
        }
        made.set(made.get() + size);
        g.id = *id;
        vectorcraft_render::effects::settle_object_pieces(d, &mut g, super::flatten::in_clipping_path(d, *id));
        fresh_ids(d, &mut g);
        *d.node_mut(*id).ok_or(EngineError::NoNode(*id))? = g;
        count += 1;
    }
    Ok(count)
}

/// Whether a pattern painted by `i` holds transparency, including the paint and shape opacity
/// and blending mode. With `include_stroke`, also check a clipping path's painted stroke.
fn transparent_pattern_paint(
    d: &Document,
    l: &Node,
    i: &AppearanceItem,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    levels: u32,
    include_stroke: bool,
) -> bool {
    let shape = d.ancestry(l.id).unwrap_or_default().iter().filter_map(|a| d.node(*a)).any(blended);
    pattern_paint_holds_transparent_image(d, i, see_through, colorize, shape, levels, include_stroke)
}

/// Whether `i` paints pattern tiles with transparency down to `levels` patterns.
fn pattern_paint_holds_transparent_image(
    d: &Document,
    i: &AppearanceItem,
    keys: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    on: bool,
    levels: u32,
    include_stroke: bool,
) -> bool {
    if levels == 0 || !i.visible() || matches!(i, AppearanceItem::Stroke(stroke) if !include_stroke || stroke.width <= 0.0) {
        return false;
    }
    let Paint::Pattern { pattern, .. } = i.paint() else { return false };
    let Some(def) = d.pattern(pattern) else { return false };
    let on = on || i.opacity() < 1.0 || i.blend() != BlendMode::Normal;
    def.art.iter().any(|a| transparent_image(d, a, keys, colorize, on, levels - 1))
}

/// Whether `n` has opacity or a blending mode of its own.
fn blended(n: &Node) -> bool {
    n.opacity < 1.0 || n.blend != BlendMode::Normal
}

/// Whether visible tile art `n` needs flattening: image pixel alpha or colorization, transparent
/// painted shapes, or pattern fills containing such art down to `levels` patterns. `on` carries
/// object and group opacity and blending into the art they contain. Hidden art doesn't count.
fn transparent_image(d: &Document, n: &Node, keys: &BTreeSet<String>, colorize: &dyn Fn(&Document, &Node) -> bool, on: bool, levels: u32) -> bool {
    if !n.visible {
        return false;
    }
    let on = on || blended(n);
    match &n.kind {
        NodeKind::Image(im) => {
            let shown = d.shown_image(n, im);
            let colorized = n.extras().colorize.is_some() && d.image_blob(&shown).is_none_or(vectorcraft_doc::ImageBlob::takes_colorize);
            let counted = n.extras().colorize.is_some() && colorize(d, n);
            // A colorized image that `colorize` leaves out is written in its color.
            on || counted || (!colorized && (keys.contains(&im.key) || keys.contains(&shown.key)))
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            (n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none()) && (on || n.shows_transparency_with(&|c| colorize(d, c))))
                || n.appearance.items.iter().any(|i| pattern_paint_holds_transparent_image(d, i, keys, colorize, on, levels, false))
        }
        NodeKind::Mesh(mesh) => on || mesh.points.iter().any(|p| p.opacity < 1.0),
        _ => n.children().is_some_and(|ch| ch.iter().any(|c| transparent_image(d, c, keys, colorize, on, levels))),
    }
}

/// Path `l` with each pattern fill turned into the tiles it paints over the box of the outline it
/// fills, in a clip group shaped like that outline with the fill's opacity, blend mode and effects
/// other than geometry effects, in appearance order: the other items stay on plain copies of the
/// path. The path's geometry effects ([`reshaped`]) and each fill's own ([`fill_shape`]) shape
/// that outline first, as on the canvas. The tiles are drawn as the canvas draws them
/// ([`pattern_tiles`]). A pattern fill that lays no tile there stays. `None` when no pattern fill
/// lays a tile.
fn expand_patterns(d: &mut Document, l: &Node) -> Option<Node> {
    expand_patterns_where(d, l, |_, _| true, usize::MAX)
}

/// [`expand_patterns`] for only the pattern fills `which` picks: the others stay like the other
/// items, as does a pattern fill whose tiles would take the tiles of `l` past `budget` objects or
/// whose tiles have a stroke that cannot be outlined for placement. A
/// path that live-effect plug-ins paint is expanded piece by piece ([`expand_pieces`]).
fn expand_patterns_where(d: &mut Document, l: &Node, which: impl Fn(&Document, &AppearanceItem) -> bool, budget: usize) -> Option<Node> {
    if vectorcraft_render::effects::has_painted_effects(l) {
        return expand_pieces(d, l, budget, |d, piece, room| expand_piece_patterns(d, piece, &which, room));
    }
    expand_piece_patterns(d, l, which, budget)
}

/// [`expand_patterns_where`] of a path with no live-effect plug-in that paints what it returns.
fn expand_piece_patterns(d: &mut Document, l: &Node, which: impl Fn(&Document, &AppearanceItem) -> bool, budget: usize) -> Option<Node> {
    if !matches!(l.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        || !l.appearance.items.iter().any(|i| pattern_fill(d, i).is_some() && which(d, i))
    {
        return None;
    }
    let reshaped = reshaped(d, l);
    let l = reshaped.as_ref().unwrap_or(l);
    let (path, _) = node_path(l)?;
    let bounds = path.bounds()?;
    let mut parts = vec![];
    let mut rest = vec![];
    let mut expanded = false;
    // What `assemble` adds around the tiles when every picked fill expands: a copy of the path for
    // each run of other items, a group around the parts and one for the path's transparency, and
    // the path's opacity mask.
    let (mut copies, mut run, mut picked) = (0usize, false, vec![]);
    for i in &l.appearance.items {
        if let Some((f, _, _)) = pattern_fill(d, i).filter(|_| which(d, i)) {
            run = false;
            picked.push(f.opacity < 1.0 || f.blend != BlendMode::Normal);
        } else if i.visible() && !i.paint().is_none() && !run {
            (copies, run) = (copies + 1, true);
        }
    }
    let group = copies + picked.len() > 1 || !l.appearance.effects.is_empty();
    // A lone tile group with transparency of its own goes in a group for the path's.
    let transparency = blended(l) && !group && picked.first().is_some_and(|b| *b);
    let around = copies.saturating_mul(l.count()) + usize::from(group) + usize::from(transparency) + l.count_with_masks().saturating_sub(l.count());
    let mut left = budget.saturating_sub(around);
    // A fill that expands while others follow leaves room for the copy and group that those take
    // if they don't fit, and once one doesn't fit, the ones after it stay too.
    let (mut later, mut full) = (picked.len(), false);
    for item in &l.appearance.items {
        let fill = pattern_fill(d, item).filter(|_| which(d, item)).map(|(f, def, xf)| (f, def.clone(), xf));
        later -= usize::from(fill.is_some());
        let room = if later > 0 { left.saturating_sub(l.count() + 1) } else { left };
        let tiles = fill.filter(|_| !full).and_then(|(f, def, xf)| {
            let (fl, _, bounds, _) = fill_shape(d, l, item, &path, bounds)?;
            let Some(t) = pattern_tiles(d, &def, xf, bounds, room) else {
                full = true;
                return None;
            };
            (!t.is_empty()).then_some((f, fl, t, def))
        });
        let art = tiles.and_then(|(f, fl, t, def)| tile_art(d, &fl, f, &t, &def));
        full |= art.as_ref().is_some_and(|a| a.count_with_masks() > room);
        let Some(art) = art.filter(|a| a.count_with_masks() <= room) else {
            if item.visible() && !item.paint().is_none() {
                rest.push(item.clone());
            }
            continue;
        };
        left -= art.count_with_masks();
        if !rest.is_empty() {
            parts.push(unexpanded_copy(d, l, std::mem::take(&mut rest)));
        }
        parts.push(art);
        expanded = true;
    }
    if !expanded {
        return None;
    }
    if !rest.is_empty() {
        parts.push(unexpanded_copy(d, l, rest));
    }
    assemble(d, l, parts)
}

/// The tiles pattern `def` placed by `xf` lays over `bounds` in document `d`, as the canvas draws
/// them: their stroke weights and effects scale with the pattern, and when it also turns, flips,
/// stretches or shears them, the strokes (brushed ones included) and geometry effects of their
/// paths and opacity masks become filled art and their live shapes become plain paths first. The
/// same happens when it scales art with geometry effects (Roughen's detail, for one, is per inch
/// and does not scale). No tiles when it turns, flips, stretches or shears art with raster or 3D
/// effects or with a geometry effect on a group or type, or scales art with a geometry effect on a
/// group or type, which the canvas draws turned or scaled with the tile and live effects would
/// not, and when it does more than move art that holds a symbol instance, whose strokes the canvas
/// draws scaled with the tile and an instance does not scale. Random Transform effects and brushes
/// that vary at random in the art are baked first ([`seeds_baked`], [`random_brushes_baked`]).
/// A stroke that cannot be outlined for placement also yields no tiles, and so do tiles that would
/// hold more than [`MAX_TILE_WORK`] objects and points.
/// `None` when the tiles would hold more than `budget` objects.
fn pattern_tiles(d: &mut Document, def: &PatternDef, xf: Affine, bounds: Rect, budget: usize) -> Option<Vec<Node>> {
    if !moves_only(xf) && def.art.iter().any(|a| has_instances(a)) {
        return Some(vec![]);
    }
    let Some(def) = seeds_baked(d, def) else {
        return Some(vec![]);
    };
    let brushes = vectorcraft_brush::library(d);
    let Some(def) = random_brushes_baked(d, &brushes, def) else {
        return Some(vec![]);
    };
    let def = &*def;
    let per_tile = def.art.iter().map(|a| a.count_with_masks()).sum::<usize>();
    let count = def.offsets_covering(xf.inverse().transform_rect_bbox(bounds)).len();
    if count.saturating_mul(per_tile) > budget {
        return None;
    }
    if !def.copies_fit(count) {
        return Some(vec![]);
    }
    let scaling = Scaling { strokes: true, effects: Some(vectorcraft_render::effects::scale_effect), patterns: true, ..Scaling::default() };
    if scales_evenly(xf) && (moves_only(xf) || !def.art.iter().any(|a| has_geometry_effects(a))) {
        return Some(def.instances_in_with(xf, bounds, scaling));
    }
    if def.art.iter().any(|a| has_unbakeable_effects(a)) {
        return Some(vec![]);
    }
    let placed = Scaling { patterns: true, ..Scaling::default() };
    let mut tiles = def.instances_in_with(Affine::IDENTITY, xf.inverse().transform_rect_bbox(bounds), placed);
    // Outlined strokes and effects can make more objects than the art had.
    let (mut left, mut work) = (budget, MAX_TILE_WORK);
    for t in &mut tiles {
        let Some(art) = prepared(d, &brushes, t) else {
            return Some(vec![]);
        };
        *t = art;
        left = left.checked_sub(t.count_with_masks())?;
        let Some(rest) = work.checked_sub(art_size(t)) else {
            return Some(vec![]);
        };
        work = rest;
        place_art(t, xf, scaling);
    }
    Some(tiles)
}

/// Pattern `def` with each path in its art (opacity masks included) that has a random Transform
/// effect baked into filled art ([`try_bake_appearance`](vectorcraft_render::effects::try_bake_appearance))
/// while it keeps its own id: the effect takes its seed from the id, and the canvas draws the art
/// with those ids for every tile, while the tiles get ids of their own. `None` when something
/// other than a path has such an effect or a stroke cannot be outlined. The swatches and patterns
/// that live-effect plug-ins painting their pieces name are looked up in `d`.
fn seeds_baked<'a>(d: &Document, def: &'a PatternDef) -> Option<std::borrow::Cow<'a, PatternDef>> {
    if !def.art.iter().any(|a| has_seeded(a)) {
        return Some(std::borrow::Cow::Borrowed(def));
    }
    let mut def = def.clone();
    def.art = def.art.iter().map(|a| bake_seeded(d, a).map(Arc::new)).collect::<Option<_>>()?;
    Some(std::borrow::Cow::Owned(def))
}

/// Pattern `def` with each path in its art (opacity masks included) whose stroke has a brush that
/// varies at random ([`draws_random_art`]) [`prepared`] where the pattern defines it: the brush
/// takes its seed from the path's points, and the canvas draws the art there for every tile.
/// `None` when a stroke cannot be outlined.
fn random_brushes_baked<'a>(
    d: &mut Document,
    brushes: &[vectorcraft_brush::Brush],
    def: std::borrow::Cow<'a, PatternDef>,
) -> Option<std::borrow::Cow<'a, PatternDef>> {
    if !def.art.iter().any(|a| has_random_brush(d, brushes, a)) {
        return Some(def);
    }
    let mut def = def.into_owned();
    def.art = def.art.iter().map(|a| bake_random_brushes(d, brushes, a).map(Arc::new)).collect::<Option<_>>()?;
    Some(std::borrow::Cow::Owned(def))
}

/// Does the brush of `st` ([`stroke_brush`]), with the stroke's own brush settings, draw different
/// art for different points: a calligraphic or scatter brush with Random variation, or a bristle
/// brush?
fn draws_random_art(d: &Document, brushes: &[vectorcraft_brush::Brush], st: &StrokeLayer) -> bool {
    use vectorcraft_brush::{BrushKind, Variation};
    let Some(brush) = stroke_brush(d, brushes, st) else { return false };
    let edited = if st.brush_options.is_empty() { None } else { brush.with_stroke_options(&st.brush_options).ok() };
    let b = edited.as_ref().unwrap_or(&brush);
    match &b.kind {
        BrushKind::Calligraphic(c) => c.modes().contains(&Variation::Random),
        BrushKind::Scatter(s) => s.modes().contains(&Variation::Random),
        BrushKind::Bristle(_) => true,
        BrushKind::Art(_) | BrushKind::Pattern(_) => false,
    }
}

/// Is `n` a path with a visible stroke whose brush varies at random ([`draws_random_art`])?
fn random_brushed(d: &Document, brushes: &[vectorcraft_brush::Brush], n: &Node) -> bool {
    let random = |st: &StrokeLayer| st.visible && draws_random_art(d, brushes, st);
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if random(st)))
}

/// Does `n`, something in it or one of their opacity masks have a stroke whose brush varies at
/// random ([`random_brushed`])?
fn has_random_brush(d: &Document, brushes: &[vectorcraft_brush::Brush], n: &Node) -> bool {
    random_brushed(d, brushes, n)
        || n.extras().mask.as_ref().is_some_and(|m| has_random_brush(d, brushes, &m.art))
        || (!matches!(n.kind, NodeKind::Compound { .. }) && n.children().is_some_and(|c| c.iter().any(|c| has_random_brush(d, brushes, c))))
}

/// `n` with the paths in it whose brush varies at random [`prepared`] ([`random_brushes_baked`]).
/// `None` when a stroke cannot be outlined.
fn bake_random_brushes(d: &mut Document, brushes: &[vectorcraft_brush::Brush], n: &Node) -> Option<Node> {
    if !has_random_brush(d, brushes, n) {
        return Some(n.clone());
    }
    if random_brushed(d, brushes, n) {
        return prepared(d, brushes, n);
    }
    let mut n = n.clone();
    if !matches!(n.kind, NodeKind::Compound { .. }) {
        for c in n.children_mut().into_iter().flatten() {
            *c = Arc::new(bake_random_brushes(d, brushes, c)?);
        }
    }
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        m.art = Arc::new(bake_random_brushes(d, brushes, &m.art)?);
    }
    Some(n)
}

/// Does `n`, something in it or one of their opacity masks have a visible geometry effect?
fn has_geometry_effects(n: &Node) -> bool {
    let geometry = |e: &vectorcraft_doc::Effect| e.visible && vectorcraft_render::effects::is_geometry(&e.id);
    n.appearance.effects.iter().any(geometry)
        || n.appearance.items.iter().any(|i| i.effects().iter().any(geometry))
        || n.extras().mask.as_ref().is_some_and(|m| has_geometry_effects(&m.art))
        || n.children().is_some_and(|c| c.iter().any(|c| has_geometry_effects(c)))
}

/// Does `n`, something in it or one of their opacity masks hold a symbol instance?
fn has_instances(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. })
        || n.extras().mask.as_ref().is_some_and(|m| has_instances(&m.art))
        || n.children().is_some_and(|c| c.iter().any(|c| has_instances(c)))
}

/// Does `a` only move (no scale, turn, flip, stretch or shear)?
fn moves_only(a: Affine) -> bool {
    let [m0, m1, m2, m3, _, _] = a.as_coeffs();
    let eps = 1e-9;
    (m0 - 1.0).abs() <= eps && m1.abs() <= eps && m2.abs() <= eps && (m3 - 1.0).abs() <= eps
}

/// Does `n` have a visible Transform effect with Random on, its own or a fill's or stroke's?
fn seeded_here(n: &Node) -> bool {
    n.appearance.effects.iter().any(seeded) || n.appearance.items.iter().any(|i| i.effects().iter().any(seeded))
}

/// Does `n`, something in it or one of their opacity masks have a random Transform effect
/// ([`seeded_here`])?
pub(crate) fn has_seeded(n: &Node) -> bool {
    seeded_here(n)
        || n.extras().mask.as_ref().is_some_and(|m| has_seeded(&m.art))
        || (!matches!(n.kind, NodeKind::Compound { .. }) && n.children().is_some_and(|c| c.iter().any(|c| has_seeded(c))))
}

/// `n` with the paths in it that have a random Transform effect baked ([`seeds_baked`]). `None`
/// when something else has one or a stroke cannot be outlined. The swatches and patterns that
/// live-effect plug-ins painting their pieces name are looked up in `d`.
pub(super) fn bake_seeded(d: &Document, n: &Node) -> Option<Node> {
    if !has_seeded(n) {
        return Some(n.clone());
    }
    let mut n = if seeded_here(n) {
        if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            return None;
        }
        vectorcraft_render::effects::try_bake_appearance(Some(d), n).ok()??
    } else {
        n.clone()
    };
    if !matches!(n.kind, NodeKind::Compound { .. }) {
        for c in n.children_mut().into_iter().flatten() {
            *c = Arc::new(bake_seeded(d, c)?);
        }
    }
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        m.art = Arc::new(bake_seeded(d, &m.art)?);
    }
    Some(n)
}

/// Does `n`, something in it or one of their opacity masks have a visible effect that [`prepared`]
/// cannot bake: a raster or 3D effect, or a geometry effect on something other than a path?
fn has_unbakeable_effects(n: &Node) -> bool {
    use vectorcraft_render::effects::{is_geometry, is_raster, is_three_d};
    let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let unbakeable = |e: &vectorcraft_doc::Effect| e.visible && (is_raster(&e.id) || is_three_d(&e.id) || (!path && is_geometry(&e.id)));
    n.appearance.effects.iter().any(unbakeable)
        || n.appearance.items.iter().any(|i| i.effects().iter().any(unbakeable))
        || n.extras().mask.as_ref().is_some_and(|m| has_unbakeable_effects(&m.art))
        || n.children().is_some_and(|c| c.iter().any(|c| has_unbakeable_effects(c)))
}

/// Tile art `n` ready for a turn, flip, stretch or shear: the strokes and geometry effects of its
/// paths baked ([`baked`], [`outline_brushed`]) and its live shapes turned into plain paths (a
/// stretch would rebuild their corners round), in its opacity masks too.
/// `None` when a stroke cannot be outlined.
fn prepared(d: &mut Document, brushes: &[vectorcraft_brush::Brush], n: &Node) -> Option<Node> {
    let mut t = baked(d, n)?;
    outline_brushed(d, brushes, &mut t)?;
    drop_live(&mut t);
    prepare_masks(d, brushes, &mut t)?;
    Some(t)
}

/// Prepare the opacity masks of `n` and of everything in it ([`prepared`]).
/// Returns `None` when a stroke in a mask cannot be outlined. Earlier masks are already
/// prepared, and the caller drops the copy.
fn prepare_masks(d: &mut Document, brushes: &[vectorcraft_brush::Brush], n: &mut Node) -> Option<()> {
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        m.art = Arc::new(prepared(d, brushes, &m.art)?);
    }
    for c in n.children_mut().into_iter().flatten() {
        prepare_masks(d, brushes, Arc::make_mut(c))?;
    }
    Some(())
}

/// `n` with each path in it that has a brushed stroke turned into filled art and brush art
/// ([`try_outline_strokes`]). Returns `None` if outlining fails.
fn outline_brushed(d: &mut Document, brushes: &[vectorcraft_brush::Brush], n: &mut Node) -> Option<()> {
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        let brushed = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some()));
        if brushed && let Some(o) = try_outline_strokes(d, brushes, n).ok()? {
            *n = o;
        }
        return Some(());
    }
    for c in n.children_mut().into_iter().flatten() {
        outline_brushed(d, brushes, Arc::make_mut(c))?;
    }
    Some(())
}

/// Is `a` a move and a positive uniform scale (which brush nibs, strokes and effects follow by
/// scaling alone)?
fn scales_evenly(a: Affine) -> bool {
    let [m0, m1, m2, m3, _, _] = a.as_coeffs();
    let eps = 1e-9 * m0.abs().max(m3.abs());
    m0 > 0.0 && m1.abs() <= eps && m2.abs() <= eps && (m0 - m3).abs() <= eps
}

/// `n` with the strokes and geometry effects of each path in it baked into filled art
/// ([`try_bake_appearance`](vectorcraft_render::effects::try_bake_appearance)), with the swatches and
/// patterns that live-effect plug-ins painting their pieces name looked up in `d`. `None` if outlining fails.
fn baked(d: &Document, n: &Node) -> Option<Node> {
    if let Some(b) = vectorcraft_render::effects::try_bake_appearance(Some(d), n).ok()? {
        return Some(b);
    }
    let mut n = n.clone();
    for c in n.children_mut().into_iter().flatten() {
        *c = Arc::new(baked(d, c)?);
    }
    Some(n)
}

/// Pattern tiles `tiles` of fill `f` of path `l` as a clip group shaped like `l` that isolates
/// their blending (as the canvas draws a tile on its own), with the fill's opacity, blend mode and
/// effects other than geometry effects ([`fill_effects`]). `def`: their pattern. The tiles of an
/// overprinting fill overprint in a group that is not isolated, as an isolated group knocks out
/// ([`overprint_tiles`]), unless art in them could blend with what is under the object.
fn tile_art(d: &mut Document, l: &Node, f: &FillLayer, tiles: &[Node], def: &PatternDef) -> Option<Node> {
    let mut clip = styled_copy(d, l, vec![]);
    as_clipping_path(&mut clip).ok()?;
    let mut tiles: Vec<Node> = tiles.iter().map(|t| d.reid(t)).collect();
    let overprints = f.overprint && f.blend == BlendMode::Normal && !tiles.iter().take(def.art.len()).any(may_blend_through);
    if overprints {
        overprint_tiles(&mut tiles, def);
    }
    let children = std::iter::once(clip).chain(tiles).map(Arc::new).collect();
    let mut art = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
    art.isolate = !overprints;
    let mut art = with_transparency(d, art, f.opacity, f.blend);
    art.appearance.effects = fill_effects(l, f);
    Some(art)
}

/// Can tile art `n` blend with the art under the object: with a blend mode of its own, or one that
/// a symbol, a placed document, a brush or a visible effect in it can have?
fn may_blend_through(n: &Node) -> bool {
    if !n.visible {
        return false;
    }
    let mut may = false;
    n.walk(&mut |c| {
        let shown = |e: &[vectorcraft_doc::Effect]| e.iter().any(|e| e.visible);
        let frame = match &c.kind {
            NodeKind::Text(t) => t.type_path_paint.as_deref(),
            _ => None,
        };
        let mut items = c.appearance.items.iter().chain(frame.into_iter().flat_map(|a| &a.items)).filter(|i| i.visible());
        may = may
            || matches!(c.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
            || matches!(&c.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()))
            || shown(&c.appearance.effects)
            || frame.is_some_and(|a| shown(&a.effects))
            || items.any(|i| {
                let brushed = matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
                shown(i.effects()) || (!i.paint().is_none() && (brushed || i.blend() != BlendMode::Normal))
            });
    });
    may || n.blend != BlendMode::Normal || (!n.isolate && n.blends_through())
}

/// Make `tiles`, the placed art of pattern `def`, overprint what is under them as the pattern fill
/// does. A fill overprints as one, so the colors of the tiles don't mix with each other: a paint
/// over a different paint of its tile keeps knocking out, unless it would look the same ([`hides`]).
/// Where the art of a tile can reach the next tile, so does each paint that differs from another one
/// of the tile. Every tile gets the same overprints.
fn overprint_tiles(tiles: &mut [Node], def: &PatternDef) {
    let (first, others) = tiles.split_at_mut(def.art.len().min(tiles.len()));
    if first.is_empty() {
        return;
    }
    let mut under = vec![];
    // The instance at no offset draws the art moved by the tile's origin. Brushes and effects, which
    // can be plain art in `tiles` already, reach past the box of what they are on.
    let art = def.art.iter().filter_map(|a| a.visual_bounds()).reduce(|a, b| a.union(b)).map(|b| b - def.tile.origin().to_vec2());
    if def.art.iter().any(|a| may_blend_through(a)) || art.is_none_or(|art| def.offsets_covering(art).len() != 1) {
        for n in first.iter() {
            overprint_art(&mut n.clone(), &mut under);
        }
        let anywhere = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);
        under.iter_mut().for_each(|(b, _)| *b = anywhere);
    }
    for n in first.iter_mut() {
        overprint_art(n, &mut under);
    }
    for tile in others.chunks_mut(first.len()) {
        tile.iter_mut().zip(first.iter()).for_each(|(n, marked)| copy_overprints(marked, n));
    }
}

/// [`overprint_tiles`] for `n`, art over the paints `under`, to which its own are added: the box of
/// each and its color, `None` for one that is not a flat opaque color.
fn overprint_art(n: &mut Node, under: &mut Vec<(Rect, Option<Paint>)>) {
    if !n.visible {
        return;
    }
    let Some(b) = n.visual_bounds() else { return };
    if !n.has_default_transparency() {
        under.push((b, None));
        return;
    }
    let below = n.appearance.contents_at();
    overprint_items(&mut n.appearance.items[..below], b, under);
    match &mut n.kind {
        // A compound path paints its outline with its own fills and strokes alone.
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {}
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            for c in children {
                overprint_art(Arc::make_mut(c), under);
            }
        }
        NodeKind::Text(t) => {
            if let Some(frame) = t.type_path_paint.as_deref_mut() {
                overprint_items(&mut frame.items, b, under);
            }
            let mut own = vec![];
            for style in t.runs.iter_mut().map(|r| &mut r.style) {
                let (fills, strokes) = (!style.fill.is_none(), style.has_stroke());
                style.overprint_fill |= fills && overprints_over(&style.fill, b, under);
                style.overprint_stroke |= strokes && overprints_over(&style.stroke, b, under) && (!fills || hides(&style.stroke, &style.fill));
                for paint in [fills.then_some(&style.fill), strokes.then_some(&style.stroke)].into_iter().flatten() {
                    if !own.contains(paint) {
                        own.push(paint.clone());
                    }
                }
            }
            under.extend(own.into_iter().map(|p| (b, flat_color(&p))));
        }
        NodeKind::Image(_) => {
            // The color fades with the pixels: it hides nothing, and no color over it is known to hide it.
            if n.extras().colorize.as_deref().is_some_and(|p| !p.is_none()) && !under.iter().any(|(r, _)| overlap(*r, b)) {
                n.extras_mut().colorize_overprint = true;
            }
            under.push((b, None));
        }
        _ => under.push((b, None)),
    }
    overprint_items(&mut n.appearance.items[below..], b, under);
}

/// `paint` when it is one color everywhere.
fn flat_color(paint: &Paint) -> Option<Paint> {
    matches!(paint, Paint::Solid { .. }).then(|| paint.clone())
}

/// [`overprint_art`] for the fills and strokes `items` of an object that paints inside `b`.
fn overprint_items(items: &mut [AppearanceItem], b: Rect, under: &mut Vec<(Rect, Option<Paint>)>) {
    for i in items {
        if !i.visible() || i.paint().is_none() || matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0) {
            continue;
        }
        if overprints_over(i.paint(), b, under) {
            *i.overprint_mut() = true;
        }
        under.push((b, flat_color(i.paint()).filter(|_| i.opacity() >= 1.0)));
    }
}

/// Does `paint`, drawn inside `b`, look the same over the paints `under` when it overprints them?
fn overprints_over(paint: &Paint, b: Rect, under: &[(Rect, Option<Paint>)]) -> bool {
    under.iter().all(|(r, p)| !overlap(*r, b) || p.as_ref().is_some_and(|p| hides(paint, p)))
}

/// Do `a` and `b` share an area?
fn overlap(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

/// Does flat color `top` cover all of flat color `under` when it overprints it: the same paint, or
/// colors without a swatch of which `top` has at least as much of every ink? The inks of different
/// RGB colors depend on the color settings.
fn hides(top: &Paint, under: &Paint) -> bool {
    if top == under {
        return true;
    }
    let (Paint::Solid { color: top, swatch: None, .. }, Paint::Solid { color: under, swatch: None, .. }) = (top, under) else { return false };
    match (*top, *under) {
        (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) => c >= c2 && m >= m2 && y >= y2 && k >= k2,
        (Color::Gray { k }, Color::Gray { k: k2 }) => k >= k2,
        _ => false,
    }
}

/// Give the paints of `to` and of the art in it the overprint of those of `from`, another copy of
/// the same art.
fn copy_overprints(from: &Node, to: &mut Node) {
    for (i, marked) in to.appearance.items.iter_mut().zip(&from.appearance.items) {
        *i.overprint_mut() = marked.overprint();
    }
    if from.extras().colorize_overprint && !to.extras().colorize_overprint {
        to.extras_mut().colorize_overprint = true;
    }
    if let (NodeKind::Text(marked), NodeKind::Text(t)) = (&from.kind, &mut to.kind) {
        if let (Some(marked), Some(frame)) = (&marked.type_path_paint, t.type_path_paint.as_deref_mut()) {
            for (i, marked) in frame.items.iter_mut().zip(&marked.items) {
                *i.overprint_mut() = marked.overprint();
            }
        }
        for (r, marked) in t.runs.iter_mut().zip(&marked.runs) {
            (r.style.overprint_fill, r.style.overprint_stroke) = (marked.style.overprint_fill, marked.style.overprint_stroke);
        }
    }
    for (c, marked) in to.children_mut().into_iter().flatten().zip(from.children().into_iter().flatten()) {
        copy_overprints(marked, Arc::make_mut(c));
    }
}

/// The color and opacity gradient fill `g` paints at a document point of an object whose box is
/// `bounds`, with the end colors continuing past the ends. In an RGB document, stops keep their
/// shared color model, or mix in display RGB when their models differ. In a CMYK document,
/// expanded stops (including generated midpoint colors) that are not all CMYK or all gray, or
/// that a method other than Classic mixes, separate through the document's own profiles and mix
/// as inks ([`as_drawn`]). Freeform points mix in their shared model in either document mode
/// ([`vectorcraft_color::Freeform::model_field`]). When their models differ, a CMYK document
/// separates the points through its own profiles and mixes the inks; an RGB document mixes them
/// in display RGB.
pub(crate) fn gradient_sampler<'a>(g: &'a GradientPaint, bounds: Rect, doc: &Document) -> Box<dyn Fn(Point) -> (Color, f32) + 'a> {
    if g.gradient.kind == GradientKind::Freeform {
        let b = bounds.abs();
        let (mut freeform, scale) = (g.freeform_on(b), spread_scale(b));
        if freeform.shared_model().is_none()
            && let Some(to) = super::paint::StoreIn::document(doc)
        {
            let (cms, intent) = (to.cms(), to.cms().settings().intent);
            for p in &mut freeform.to_mut().points {
                let [c, m, y, k] = cms.to_cmyk(&p.color, intent);
                p.color = Color::cmyk(c, m, y, k);
            }
        }
        let field = freeform.model_field(scale);
        return Box::new(move |p| field.sample(p));
    }
    let (geom, spread, kind) = (g.resolve(bounds), g.gradient.spreader(), g.gradient.kind);
    let mixed = as_drawn(&g.gradient, doc);
    Box::new(move |p| mixed.sample_keep_model(spread(geom.param_at(kind, p)) as f32))
}

/// Gradient `g` as the canvas mixes its colors in document `d`: in a CMYK document, its stops
/// separated through the document's own profiles and mixed as inks where they would not already
/// mix that way ([`vectorcraft_color::Gradient::in_inks`]); otherwise `g` as it is.
fn as_drawn<'g>(g: &'g Gradient, d: &Document) -> std::borrow::Cow<'g, Gradient> {
    use std::borrow::Cow;
    if g.mixes_as_inks() {
        return Cow::Borrowed(g);
    }
    let Some(to) = super::paint::StoreIn::document(d) else { return Cow::Borrowed(g) };
    let (cms, intent) = (to.cms(), to.cms().settings().intent);
    g.in_inks(|c| cms.to_cmyk(c, intent)).map_or(Cow::Borrowed(g), Cow::Owned)
}

/// For stops repeated by [`padded_on`]: where along the vector (0 to 1) their first run starts and
/// how many runs lie evenly from there to 1.
type Runs = Option<(f64, usize)>;

/// `g` placed on box `bounds` as a gradient that pads past its ends: a linear, radial or diamond
/// gradient that repeats or reflects with its stops repeated as many times as the box needs
/// ([`vectorcraft_color::Gradient::padded_over`]), a conic one with its stops repeated around the
/// turn ([`vectorcraft_color::Gradient::unrolled`]); others as they are. With it, for the repeated
/// stops, where along the vector (0 to 1) their first run starts and how many runs lie evenly from
/// there to 1. `None` when the box needs more runs than are written
/// ([`vectorcraft_color::Padded::capped`]): the gradient stays.
fn padded_on(g: &GradientPaint, bounds: Rect) -> Option<(std::borrow::Cow<'_, GradientPaint>, Runs)> {
    use std::borrow::Cow;
    if !g.gradient.is_spread() {
        return Some((Cow::Borrowed(g), None));
    }
    let geom = g.resolve(bounds);
    match g.gradient.padded_over(&geom, bounds) {
        Some(p) if p.capped => None,
        Some(p) => {
            let runs = Some((p.first, p.runs));
            Some((Cow::Owned(GradientPaint { gradient: p.gradient, geom: Some(p.geom), angle: p.geom.angle_deg(), ..g.clone() }), runs))
        }
        None => {
            let runs = Some((0.0, g.gradient.repeat_count() as usize));
            Some((Cow::Owned(GradientPaint { gradient: g.gradient.unrolled().into_owned(), geom: Some(geom), ..g.clone() }), runs))
        }
    }
}

/// The edges (gradient parameters, from `lo` to `hi`) of about `n` bands [`Frame::pieces`] cuts:
/// evenly spaced, or for stops repeated in `runs` ([`padded_on`]: where the first run starts and
/// how many runs lie evenly from there to 1) the same whole number of bands in each run between
/// `lo` and `hi` (at least one, about `n` in all), so every run starts on an edge and no band
/// holds two runs' colors.
fn band_edges(lo: f64, hi: f64, n: usize, runs: Option<(f64, usize)>) -> Vec<f64> {
    let n = n.max(1);
    let even = || {
        let step = (hi - lo) / n as f64;
        (0..=n).map(|k| lo + k as f64 * step).collect()
    };
    let Some((first, count)) = runs.filter(|&(first, count)| count > 0 && (0.0..1.0).contains(&first)) else { return even() };
    let run = (1.0 - first) / count as f64;
    let (from, to) = (lo.max(first), hi.min(1.0));
    let shown = (to - from) / run;
    if !(shown > 0.0 && shown.is_finite()) {
        return even();
    }
    let step = run / (n as f64 / shown).round().max(1.0);
    // Both whole numbers of steps from `first`, at most `n` plus the runs shown, plus one.
    let (k0, k1) = (((from - first) / step).ceil(), ((to - first) / step).floor());
    let mut edges = vec![lo];
    for k in (k0 as usize)..(k1 as usize).saturating_add(1) {
        let t = first + k as f64 * step;
        if t > edges.last().copied().unwrap_or(lo) + 1e-12 && t < hi - 1e-12 {
            edges.push(t);
        }
    }
    edges.push(hi);
    edges
}

/// Where the colour changes along a gradient between parameters `t0` and `t1`: both ends, every
/// stop between them (in its own colour, so coincident stops keep a sharp edge) and every midpoint
/// off the centre, as (parameter, colour, opacity) in order, with more between them where they
/// are over `max_gap` apart. The colour is linear in display RGB between neighbours, as the
/// canvas draws it.
fn breaks(g: &Gradient, t0: f64, t1: f64, max_gap: f64) -> Vec<(f64, (Color, f32))> {
    let at = |t: f64| (t, g.sample_keep_model(t as f32));
    let mut v = vec![at(t0)];
    // A Perceptual gradient, or one mixed around the hue wheel, curves between its stops: the mesh
    // takes a column at each of the stops its expansion adds, so the linear mix between columns
    // follows that curve. The gradient's own stops are added below, and its midpoints are among
    // the curve's stops.
    let classic = g.method.is_classic();
    if !classic {
        let mut own: Vec<f32> = g.stops.iter().map(|s| s.offset).collect();
        own.sort_by(f32::total_cmp);
        let between = |o: &f32| own.binary_search_by(|s| s.total_cmp(o)).is_err();
        v.extend(g.expanded().map(|(o, ..)| o).filter(between).map(f64::from).filter(|o| *o > t0 && *o < t1).map(at));
    }
    for (i, s) in g.stops.iter().enumerate() {
        let o = s.offset as f64;
        if o > t0 && o < t1 {
            v.push((o, (s.color, s.opacity)));
        }
        if let Some(n) = g.stops.get(i + 1)
            && classic
            && (s.midpoint - 0.5).abs() > 1e-3
        {
            let m = f64::from(s.half_mix_offset(n));
            if m > t0 && m < t1 {
                v.push(at(m));
            }
        }
    }
    v.push(at(t1));
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::with_capacity(v.len());
    for w in v.windows(2) {
        out.push(w[0]);
        let (a, b) = (w[0].0, w[1].0);
        let n = ((b - a) / max_gap).ceil() as usize;
        out.extend((1..n).map(|k| at(a + (b - a) * k as f64 / n as f64)));
    }
    out.extend(v.last().copied());
    out
}

/// A linear or radial gradient's geometry over an object's box: its start, the vector to its
/// end, the vector across it (radial: the ellipse's other axis), and the parameter ranges that
/// cover the box (linear: along the vector `t0..t1` and across it `s0..s1` in points; radial:
/// `0..t1`, each level's ellipse centred on the way from the focal point to the start).
/// A conic gradient also has its placement, the box and the radius in its frame that reaches
/// past the box's corners ([`Frame::pieces`] and [`Frame::mesh`] go around its center). A
/// diamond gradient has its frame ([`vectorcraft_color::GradientGeom::diamond_frame`]; `None`
/// when it has no extent), the box and the level of the square that reaches its corners.
struct Frame {
    conic: Option<(vectorcraft_color::GradientGeom, Rect, f64)>,
    diamond: Option<(Option<Affine>, Rect, f64)>,
    radial: bool,
    start: Point,
    focal: Point,
    along: Vec2,
    across: Vec2,
    t0: f64,
    t1: f64,
    s0: f64,
    s1: f64,
}

impl Frame {
    fn new(g: &GradientPaint, bounds: Rect) -> Self {
        let geom = g.resolve(bounds);
        let radial = g.gradient.kind == GradientKind::Radial;
        // A vector of no length paints as one pointing right (as the canvas does).
        let along = if geom.start.distance(geom.end) < 1e-9 { Vec2::new(1.0, 0.0) } else { geom.end - geom.start };
        let normal = Vec2::new(-along.y, along.x) / along.hypot();
        let across = if radial { normal * along.hypot() * geom.aspect } else { normal };
        let corners = [bounds.origin(), Point::new(bounds.x1, bounds.y0), Point::new(bounds.x1, bounds.y1), Point::new(bounds.x0, bounds.y1)];
        let range = |f: &dyn Fn(Point) -> f64| corners.iter().map(|c| f(*c)).fold((f64::MAX, f64::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)));
        let (mut t0, mut t1) = range(&|c| (c - geom.start).dot(along) / along.hypot2());
        let (s0, s1) = range(&|c| (c - geom.start).dot(normal));
        if radial {
            let geom = vectorcraft_color::GradientGeom { end: geom.start + along, ..geom };
            (t0, t1) = (0.0, range(&|c| geom.param_at(GradientKind::Radial, c)).1);
        }
        // Keep a sliver of span so the art maps back invertibly.
        t1 = t1.max(t0 + 1e-6);
        let conic = (g.gradient.kind == GradientKind::Conic).then(|| {
            let to_unit = geom.conic_frame().inverse();
            let reach = corners.iter().map(|c| (to_unit * *c).to_vec2().hypot()).fold(0.0f64, f64::max).max(1e-6);
            // Past the corners, and far enough out that the chords between columns at most
            // CONIC_MESH_GAP of a turn apart stay outside them.
            let reach = if reach.is_finite() { reach * 1.01 / (std::f64::consts::PI * CONIC_MESH_GAP).cos() } else { 1.0 };
            (geom, bounds, reach)
        });
        let diamond = (g.gradient.kind == GradientKind::Diamond).then(|| {
            let reach = corners.iter().map(|c| geom.param_at(GradientKind::Diamond, *c)).fold(0.0f64, f64::max);
            (geom.diamond_frame(), bounds, if reach.is_finite() { reach.max(1e-6) * 1.01 } else { 1.0 })
        });
        Self { conic, diamond, radial, start: geom.start, focal: geom.focal_point(), along, across, t0, t1, s0, s1 }
    }

    /// Linear: the point at parameter `t` along and `s` across. Radial: the point at parameter `t`
    /// and angle `s` (radians).
    fn at(&self, t: f64, s: f64) -> Point {
        if self.radial {
            self.focal + (self.start - self.focal + self.along * s.cos() + self.across * s.sin()) * t
        } else {
            self.start + self.along * t + self.across * s
        }
    }

    /// A gradient mesh covering the box: columns (linear) or rings (radial) where the colour
    /// changes, so it paints the gradient exactly.
    fn mesh(&self, g: &Gradient) -> GradientMesh {
        if let Some((geom, _, reach)) = &self.conic {
            // Columns around the center where the color changes, at most CONIC_MESH_GAP of a turn
            // apart so the outer edge stays past the box; the seam is two columns in one place.
            let br = breaks(g, 0.0, 1.0, CONIC_MESH_GAP);
            let us: Vec<f64> = br.iter().map(|(t, _)| *t).collect();
            let frame = geom.conic_frame();
            let at = |u: f64, v: f64| {
                let a = u * std::f64::consts::TAU;
                frame * Point::new(reach * v * a.cos(), reach * v * a.sin())
            };
            return GradientMesh::from_grid(&us, &[0.0, 1.0], &at, &|_, c, _| br[c].1);
        }
        if let Some((frame, b, reach)) = &self.diamond {
            let Some(frame) = frame else {
                // No extent: the whole box is the last stop.
                let last = g.sample_keep_model(1.0);
                let at = |u: f64, v: f64| Point::new(b.x0 + u * b.width(), b.y0 + v * b.height());
                return GradientMesh::from_grid(&[0.0, 1.0], &[0.0, 1.0], &at, &|_, _, _| last);
            };
            // Rings of squares where the color changes, with columns at the corners: each patch
            // lies between two rings along one side, where the level runs straight across it.
            let br = breaks(g, 0.0, *reach, f64::INFINITY);
            let ts: Vec<f64> = br.iter().map(|(t, _)| t / reach).collect();
            let at = |u: f64, v: f64| *frame * (diamond_perimeter(u).to_vec2() * (v * reach)).to_point();
            const CORNERS: [f64; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
            let mut mesh = GradientMesh::from_grid(&CORNERS, &ts, &at, &|r, _, _| br[r].1);
            // Every column is at a corner, where `from_grid`'s tangent is the mean of the two
            // sides: each handle along a ring points a third of the way along its own side, so
            // the sides stay straight.
            let side = |v: f64, from: usize, to: Option<&f64>| to.map_or(craft_geom::Vec2::ZERO, |&u| (at(u, v) - at(CORNERS[from], v)) / 3.0);
            for (r, &v) in ts.iter().enumerate() {
                for c in 0..CORNERS.len() {
                    if let Some(point) = mesh.points.get_mut(r * CORNERS.len() + c) {
                        point.handles[0] = side(v, c, CORNERS.get(c + 1));
                        point.handles[1] = side(v, c, c.checked_sub(1).and_then(|i| CORNERS.get(i)));
                    }
                }
            }
            return mesh;
        }
        // Rings as close as the columns around them, so the mesh draws smoothly.
        let gap = if self.radial { (self.t1 - self.t0) / RADIAL_MESH_COLS as f64 } else { f64::INFINITY };
        let br = breaks(g, self.t0, self.t1, gap);
        let ts: Vec<f64> = br.iter().map(|(t, _)| (t - self.t0) / (self.t1 - self.t0)).collect();
        let t = |x: f64| self.t0 + x * (self.t1 - self.t0);
        if self.radial {
            let angles: Vec<f64> = (0..=RADIAL_MESH_COLS).map(|i| i as f64 / RADIAL_MESH_COLS as f64).collect();
            GradientMesh::from_grid(&angles, &ts, &|u, v| self.at(t(v), u * std::f64::consts::TAU), &|r, _, _| br[r].1)
        } else {
            GradientMesh::from_grid(&ts, &[0.0, 1.0], &|u, v| self.at(t(u), self.s0 + v * (self.s1 - self.s0)), &|_, c, _| br[c].1)
        }
    }

    /// `n` solid shapes covering the box in paint order, each coloured as the gradient in the
    /// middle of its band: for a linear gradient, rectangles from each band's start to the far
    /// end, for a radial one, nested ellipses (largest first), for a conic one, wedges around the
    /// center from each band's start to the seam, for a diamond one, nested squares (largest
    /// first). Each paints over the ones below except its band, so no seam shows between bands.
    /// With translucent stops each shape is just its band, so nothing doubles up. Stops repeated
    /// in `runs` ([`padded_on`]) get the same whole number of bands in each run ([`band_edges`]).
    fn pieces(&self, g: &Gradient, n: usize, runs: Option<(f64, usize)>) -> Vec<(PathData, (Color, f32))> {
        let opaque = g.stops.iter().all(|s| s.opacity >= 1.0);
        let color = |e: &[f64], k: usize| {
            let (a, b) = (e.get(k).copied().unwrap_or(0.0), e.get(k + 1).copied().unwrap_or(1.0));
            g.sample_keep_model(((a + b) / 2.0) as f32)
        };
        if let Some((geom, b, _)) = &self.conic {
            // Evenly spaced around the turn, as the wedges are.
            let n = band_edges(0.0, 1.0, n, runs).len().saturating_sub(1);
            return geom
                .conic_wedges(*b, n, opaque)
                .into_iter()
                .map(|(pts, t)| (PathData::single(SubPath::polyline(&pts, true)), g.sample_keep_model(t as f32)))
                .collect();
        }
        if let Some((frame, b, reach)) = &self.diamond {
            let Some(frame) = frame else {
                return vec![(shapes::rectangle(*b), g.sample_keep_model(1.0))];
            };
            // Nested squares about the center, largest first, as a radial gradient's ellipses.
            let edges = band_edges(0.0, *reach, n, runs);
            let square = |t: f64| -> SubPath {
                let pts: Vec<Point> = [0.0, 0.25, 0.5, 0.75].iter().map(|&u| *frame * (diamond_perimeter(u).to_vec2() * t).to_point()).collect();
                SubPath::polyline(&pts, true)
            };
            return (0..edges.len().saturating_sub(1))
                .rev()
                .map(|k| {
                    let mut shape = PathData::single(square(edges.get(k + 1).copied().unwrap_or(*reach)));
                    if !opaque && k > 0 {
                        let mut hole = square(edges.get(k).copied().unwrap_or(0.0));
                        hole.reverse();
                        shape.subpaths.push(hole);
                    }
                    (shape, color(&edges, k))
                })
                .collect();
        }
        let edges = band_edges(self.t0, self.t1, n, runs);
        let bands = edges.len().saturating_sub(1);
        let edge = |k: usize| edges.get(k).copied().unwrap_or(self.t1);
        if self.radial {
            let ellipse = |t: f64| {
                let c = self.focal + (self.start - self.focal) * t;
                let m = Affine::new([self.along.x * t, self.along.y * t, self.across.x * t, self.across.y * t, c.x, c.y]);
                shapes::ellipse(Rect::new(-1.0, -1.0, 1.0, 1.0)).transformed(m)
            };
            return (0..bands)
                .rev()
                .map(|k| {
                    let mut shape = ellipse(edge(k + 1));
                    if !opaque && k > 0 {
                        let mut hole = ellipse(edge(k)).subpaths.remove(0);
                        hole.reverse();
                        shape.subpaths.push(hole);
                    }
                    (shape, color(&edges, k))
                })
                .collect();
        }
        (0..bands)
            .map(|k| {
                let a = edge(k);
                let b = if opaque { self.t1 } else { edge(k + 1) };
                let pts = [self.at(a, self.s0), self.at(b, self.s0), self.at(b, self.s1), self.at(a, self.s1)];
                (PathData::single(SubPath::polyline(&pts, true)), color(&edges, k))
            })
            .collect()
    }
}

/// The point a fraction `u` (0..1) of the way around the square with corners (1, 0), (0, 1),
/// (-1, 0) and (0, -1), from the first: a diamond gradient's last stop in its frame.
fn diamond_perimeter(u: f64) -> Point {
    const CORNERS: [(f64, f64); 5] = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0), (1.0, 0.0)];
    let s = if u.is_finite() { u.clamp(0.0, 1.0) * 4.0 } else { 0.0 };
    let i = (s.floor() as usize).min(3);
    let f = s - i as f64;
    let ((x0, y0), (x1, y1)) = (CORNERS.get(i).copied().unwrap_or((1.0, 0.0)), CORNERS.get(i + 1).copied().unwrap_or((1.0, 0.0)));
    Point::new(x0 + (x1 - x0) * f, y0 + (y1 - y0) * f)
}

#[cfg(test)]
mod blend_id_tests {
    use super::*;
    use crate::tests::blendfidelity::{blend_middle, stretched_blend};

    #[test]
    fn numbering_expanded_live_art_keeps_blend_matches() {
        let mut doc = Document::new(100.0, 100.0);
        let blend = stretched_blend(&mut doc);
        let expected = blend_middle(&blend);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(blend)]);
        fresh_ids(&mut doc, &mut group);
        assert_eq!(blend_middle(&group.children().unwrap()[0]), expected);
    }
}
