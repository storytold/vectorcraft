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

use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathData, Point, Rect, SubPath, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_color::freeform::spread_scale;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::appearance::{AppearanceItem, FillLayer};
use vectorcraft_doc::live::GradientMesh;
use vectorcraft_doc::open_fills::{CLOSED_PARTS, OPEN_PARTS, clear_open_fills, joins_members, keeps_open, parts};
use vectorcraft_doc::random_transform::settle_own;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, TextObject};
pub(super) use vectorcraft_flatten::expand::bake_seeded;
use vectorcraft_flatten::expand::{drop_live, expand_patterns_where, expand_pieces, fill_effects, pattern_fill, unexpanded_copy, with_path};
pub(crate) use vectorcraft_flatten::expand::{expand_transparent_image_patterns, fill_shape, has_seeded, reshaped};
#[cfg(test)]
pub(crate) use vectorcraft_flatten::expand::{expand_transparent_image_patterns_within, fresh_ids, has_transparent_image_patterns};

use super::dimension::EndedLink;
use super::edit::selected_roots;
use super::effectcmd::{
    EFFECT_INCOMPLETE, EFFECTS_LEFT, PATTERN_NESTING_LIMIT, PATTERNS_LEFT, RASTER_EFFECTS_LEFT, STROKE_TOO_COMPLEX, STROKES_LEFT,
};
use super::intertwine::Arrivals;
use super::menucmds::{run_raw, squash};
use super::object::as_clipping_path;
use super::pathops::{assemble, node_path, outlinable, replace_leaves, styled_copy, with_transparency, with_trim_param};
use super::place::document::Passes;
use super::textwrap_results::{WRAPS_DROPPED, append_warning, note_dropped, warn_dropped, with_dropped};
use super::{CommandSpec, EngineError, Result, Session, bad, cmd, has_selection, number_or, switch_or, text_param};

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
            "{trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry), object?: true (symbol instances without effects (their fills' and strokes' included) and not in perspective → their art, as Break Link to Symbol places it (the instances that art holds stay instances, and so does an instance that is a clipping path or in one, where it adds nothing to the region: one in an envelope there stays undistorted, and a repeat's copies with sampled colors stay linked), type → outlines (its own fills and strokes on paths of its whole outline, which Fill and Stroke expand; Expand fails and changes nothing if a perspective type object's geometry effects are too complex to apply in full or their plug-in fails, is missing or is turned off, or if the art of an inline graphic they reshape can't be made in full), live shapes → paths, effects baked, blends → groups of their steps, including blends inside generated steps (too many generated objects fail the entire Expand), repeats → groups of their instances, Intertwine groups → groups of their objects and of the parts drawn over the others (clip groups), gradient meshes → groups of flat-colored pieces in their place (as object.mesh.expand), envelopes → their distorted content, placed documents → editable copies of their art, as placing the file without link gives, its symbols, patterns, swatches and images joining the document (in a clipping path, clipped to their frames, by which the path keeps clipping; a blend that holds placed documents → its steps first, so each step is a copy placed as the canvas draws it, the strokes, effects, pattern tiles and opacity masks in the art of its symbols included. A symbol whose art changes for the copies' sizes, turns or places joins as several definitions; Expand fails and changes nothing past 4,096 of them (1024 when all the copies have one place, turn and size, and for the copies outside the art of symbol instances when those do) besides one for each symbol of the file, or past the size limits for placing a file's symbols). Expand fails and changes nothing if that, or the tiles of a pattern fill, puts an object that object.intertwine.make refuses in an Intertwine group that stays one (the repeats and Intertwine groups in the art of placed documents and symbol instances become plain groups first). With Object on and Stroke off, Expand fails if a stroke too complex to outline or a geometry effect that can't be applied in full stops Expand Appearance and no other step changes the art. Expand fails and changes nothing if an envelope's content has a geometry effect that can't be applied in full), fill?: true (gradient fills → `gradient` art, pattern fills → their tiles in a clip group shaped like the object. A pattern fill stays a pattern fill when placing its tiles needs the outline of a stroke that is too complex to outline, or when its tiles would hold more than 10,000,000 objects, path and mesh points and bytes of text, with the art of their opacity masks. A path whose geometry effects can't be applied in full keeps its gradient and pattern fills, with a warning, or an error when nothing else changes. A fill that Don't Fill Open Paths hides stays a fill, on a path of the open subpaths when the path has closed ones too), stroke?: true (strokes → filled outlines, the stroked paths that baking effects leaves included; with Stroke on, Expand fails and changes nothing if a path's stroke is too complex to outline or a geometry effect on a path with strokes can't be applied in full), gradient?: \"objects\" (default: `steps` solid strips, concentric ellipses for radial gradients, wedges around the center for conic ones, nested squares for diamond ones) | \"mesh\" (a gradient mesh); both in a clip group shaped like the object (freeform gradients always become a mesh shaped like it), steps?: 1..1000 (255; a gradient that repeats or reflects gets the same whole number of them in each run, at least one, so a run starts on an object's edge; one that needs more than 256 runs across the box stays a gradient)} one undo step; a dimension whose art an option changes becomes a plain group of its art, except one selected with art it measures, directly or in groups without fills, strokes or effects of their own: its lines and label stay as they are, and if the new art no longer fits its link it stays where it was, no longer linked → {ids, linkedSampledSymbols?, warning? (a stroke outline was too complex to trim, from Expand Appearance, fills left because a geometry effect could not be applied in full, sampled symbol copies stayed linked, the art of a placed document nested too deep and was merged or left out, or the new art lost text wrap options because wrapping text around it would take too much work), warningDetails? (the same warnings as separate strings in order)}",
            has_selection,
            expand
        ),
        cmd!(
            query "object.expand.info",
            "Expand Options",
            [],
            None,
            "{} what each Expand option would change in the selection → {object, fill, stroke, gradient, appearance, symbolArt?: {fill, stroke, gradient}} (true: something to expand; gradient: a gradient fill that Fill expands (in type, on the outline Object makes of a character, or of the whole type for the type object's own fills), which Expand Gradient To applies to; appearance: appearance attributes Expand Appearance expands first, for which Object › Expand… is dimmed in the menus, as it is when object, fill and stroke are all false; symbolArt, when the selection holds symbol instances that Object expands: true when only their art holds it, which Fill and Stroke reach only with Object on)",
            has_selection,
            |s, _| {
                let roots = selected_roots(s)?;
                let e = Expandable::of(&super::dimension::without_kept(&s.doc()?.doc, &roots), &roots);
                let mut info =
                    json!({"object": e.object(), "fill": e.fill, "stroke": e.stroke, "gradient": e.gradient, "appearance": has_appearance(s)});
                if e.symbols {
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
    let drawn = super::effectcmd::DrawnFills::of(&st.doc);
    roots.iter().any(|r| super::effectcmd::expandable_in(&drawn, *r, &kept))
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
/// limits on fitting the symbols of a file are for all the calls with `passes` together.
/// Returns the symbol instances in the blends this call expands, which stay instances as those
/// of other blends do.
pub(crate) fn expand_placed_under(
    d: &mut Document,
    roots: &[NodeId],
    left: &mut usize,
    expanded_blends: &mut HashSet<NodeId>,
    passes: &mut Passes,
) -> Result<HashSet<NodeId>> {
    let is_placed = |n: &Node| matches!(n.kind, NodeKind::PlacedDocument(_));
    let placed_in = |n: &Node| ids_in(n, is_placed);
    let blends = super::live::expand_blends(d, roots, left, |n| !placed_in(n).is_empty())?;
    expanded_blends.extend(blends.iter().copied());
    if !blends.is_empty() {
        // The next lookup caches the places of all the steps together.
        d.drop_lookup_cache();
    }
    let in_blends: HashSet<NodeId> = expanded_blends.iter().filter_map(|id| d.node(*id)).flat_map(placed_in).collect();
    let ids: Vec<NodeId> = roots.iter().filter_map(|r| d.node(*r)).flat_map(placed_in).collect();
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
    /// Fill, stroke and gradient that only the art of those symbol instances holds: Fill and Stroke
    /// reach them only when Object expands the instances.
    symbol_art: [bool; 3],
}

impl Expandable {
    fn of(d: &Document, roots: &[NodeId]) -> Self {
        let mut e = Self::default();
        let drawn = super::effectcmd::DrawnFills::of(d);
        for n in roots.iter().filter_map(|r| d.node(*r)) {
            e.add(d, &drawn, n);
            e.effects |= super::effectcmd::clipping_expandable_at(&drawn, n.id);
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
                a.add(d, &drawn, &vectorcraft_doc::symbol_overrides::dynamic_art(&sym.art, inst));
            } else if seen.insert(symbol.clone()) {
                a.add(d, &drawn, &sym.art);
            }
            e.fill |= a.fill;
            e.gradient |= a.gradient;
            e.stroke |= a.stroke;
        }
        e.symbol_art = [e.fill && !own[0], e.stroke && !own[1], e.gradient && !own[2]];
        e
    }

    /// Adds what `n` and the nodes under it hold. `drawn` is of `d`.
    fn add(&mut self, d: &Document, drawn: &super::effectcmd::DrawnFills, n: &Node) {
        let e = self;
        // The members that a Pathfinder operation joins fill their open paths. A symbol's art is not
        // in the document's layers, so they are found from `n`.
        let mut joined = HashSet::new();
        if d.setup.dont_fill_open_paths {
            n.walk(&mut |g| {
                if joins_members(g) {
                    g.walk(&mut |m| {
                        joined.insert(m.id);
                    });
                }
            });
        }
        let left = super::effectcmd::left_unseen(drawn, n);
        n.walk(&mut |c| {
            let shape = matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
            e.text |= matches!(c.kind, NodeKind::Text(_));
            e.live |= matches!(c.kind, NodeKind::Path { live: Some(_), .. }) || c.extras().flare.is_some() || c.extras().generated.is_some();
            e.effects |= !left.contains(&c.id) && (!c.appearance.effects.is_empty() || super::effectcmd::clipping_child_expandable(c));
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
            let drawn = if joined.contains(&c.id) { Cow::Borrowed(c) } else { d.leaf_with_open_fills_hidden(c) };
            let own_pattern = drawn.appearance.items.iter().any(|i| pattern_fill(d, i).is_some());
            let own_gradient = drawn.appearance.items.iter().any(|i| gradient_fill(i).is_some());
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
                    _ => shape && gradient_expands(d, &drawn),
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
/// ([`gradient_expands`] on that path). A stroked glyph whose contours overlap is measured with all
/// its contours: they cover the same area as its outside, which `type.createOutlines` makes. Inline
/// graphics and color glyphs become other art. Leaves the document as it is and stops at the first
/// such path.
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
/// strikethrough bars), and the layout's bounds there; `None` when the type has no outline. It has
/// the bounds of the path that `type.createOutlines` paints with the type object's own fills and
/// strokes, and holds all contours of a stroked glyph whose contours overlap.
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

fn expand(s: &mut Session, p: &Value) -> Result<Value> {
    let mut reply = with_trim_param(s, p, C, |s| {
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
        // Each step notes the text wrap options it drops: the reply warns once for all of them.
        let result = with_dropped(|| expand_steps(s, p)).map(|(mut reply, wrap_dropped)| {
            warn_dropped(&mut reply, wrap_dropped);
            reply
        });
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
    })?;
    // Stroke trimming can supply the only warning after the expansion steps finish.
    if reply.get("warningDetails").is_none()
        && let Some(warning) = reply["warning"].as_str()
    {
        reply["warningDetails"] = json!([warning]);
    }
    Ok(reply)
}

fn expand_steps(s: &mut Session, p: &Value) -> Result<Value> {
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
    let mut passes = Passes::default();
    if object && e.placed {
        let roots = selected_roots(s)?;
        in_blends = s.edit("Expand", |d, _| expand_placed_under(d, &roots, &mut left, &mut expanded_blends, &mut passes))?;
        let (doc, roots) = (&s.doc()?.doc, selected_roots(s)?);
        e = Expandable::of(doc, &roots);
        e.symbols = super::brushsym::expandable_instances(doc, &roots).iter().any(|id| !in_blends.contains(id));
    }
    // Then the symbol instances, those in the placed documents' art included: their art expands
    // below, and the instances it holds stay instances.
    if object && e.symbols {
        let roots = selected_roots(s)?;
        // An edit that expands no instance (too many objects to make) is undone, and the
        // instances stay as they are.
        let mut expanded = None;
        let r = s.edit("Expand", |d, _| {
            let any = super::brushsym::expand_instances_under(d, &roots, &in_blends)?;
            expanded = Some(any);
            if any { Ok(()) } else { Err(EngineError::Other("Expand: nothing to expand".into())) }
        });
        if !matches!((&r, expanded), (Err(_), Some(false))) {
            r?;
        }
        e = Expandable::of(&s.doc()?.doc, &selected_roots(s)?);
        // The placed documents in the instances' art too.
        if e.placed {
            let roots = selected_roots(s)?;
            s.edit("Expand", |d, _| expand_placed_under(d, &roots, &mut left, &mut expanded_blends, &mut passes))?;
            e = Expandable::of(&s.doc()?.doc, &selected_roots(s)?);
        }
    }
    // Before the steps below copy what the groups hold, copies whose ids are new too.
    let mut arrivals = vec![Arrivals::placed(&s.doc()?.doc, &selected_roots(s)?, &refused_before)];
    // Intertwine groups before what they hold: their objects, and the copies of the parts drawn
    // over the others, expand below.
    if object && e.intertwines {
        let roots = selected_roots(s)?;
        s.edit("Expand", |d, _| super::intertwine::expand_intertwines(d, &roots, &expanded_blends, &mut left).map(|_| ()))?;
    }
    // The other blends, including blends in generated steps. Other art in their steps expands below.
    if object && e.blends {
        let roots = selected_roots(s)?;
        s.edit("Expand", |d, _| super::live::expand_blends(d, &roots, &mut left, |_| true))?;
    }
    // Repeats too: their instances are copies of art that expands below.
    let mut linked = if object && e.repeats {
        let roots = selected_roots(s)?;
        arrivals.push(Arrivals::instances_in_repeats(&s.doc()?.doc, &roots));
        s.edit_with_placed_backdrops("Expand", |d, _, placed| super::patterncmds::expand_repeats(d, &roots, placed))?
    } else {
        Vec::new()
    };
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
                contour |= doc
                    .leaf_with_open_fills_hidden(n)
                    .appearance
                    .items
                    .iter()
                    .any(|i| matches!(gradient_fill(i), Some((_, g)) if g.contour().is_some()));
            });
        }
        if contour {
            return Err(bad(C, "Contour gradients cannot be expanded to vector objects or gradient meshes. Use Rasterize to bake their appearance."));
        }
        let _ = with_dropped(|| expand_gradient_fills(s, to, &mut fills_left));
        let held = super::intertwine::refused_under(&s.doc()?.doc, &selected_roots(s)?);
        let _ = with_dropped(|| expand_pattern_fills(s, &mut fills_left));
        brought.extend(super::intertwine::refused_since(&s.doc()?.doc, &selected_roots(s)?, &held));
    }
    if s.doc()?.revision == rev0 {
        return Err(appearance.no_change_error(fills_left));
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
            return Err(appearance.no_change_error(fills_left));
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
    for note in &passes.warnings {
        reply["warning"] = match reply.get("warning").and_then(Value::as_str) {
            Some(before) => json!(format!("{before}; {note}")),
            None => json!(note),
        };
    }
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
        append_warning(result, FILLS_LEFT);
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
    /// The step's joined warning and its individual warnings in order.
    Warning {
        warning: Value,
        details: Vec<Value>,
    },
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
            Ok(mut result) => {
                let warning = result["warning"].take();
                let Value::Array(details) = result["warningDetails"].take() else {
                    return Ok(Self::NoWarning);
                };
                note_dropped(details.iter().any(|detail| detail == WRAPS_DROPPED));
                Ok(Self::Warning { warning, details })
            }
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

    /// Put the step's warnings before the warnings already in Expand's reply.
    fn add_warning(self, result: &mut Value) {
        let (warning, mut details) = match self {
            Self::Warning { warning, details } => (warning, details),
            Self::Skipped { warning, .. } => (json!(warning), vec![json!(warning)]),
            Self::NoWarning => return,
        };
        result["warning"] = match (warning.as_str(), result.get("warning").and_then(Value::as_str)) {
            (Some(step), Some(before)) => json!(format!("{step}; {before}")),
            _ => warning,
        };
        if let Some(later) = result["warningDetails"].as_array_mut() {
            details.append(later);
        }
        result["warningDetails"] = Value::Array(details);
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
                let drawn = d.leaf_with_open_fills_hidden(l);
                let own_fill = drawn.appearance.items.iter().any(|i| gradient_fill(i).is_some());
                Ok(with_whole_effects(left, own_fill, || expand_fills(d, &drawn, to).map(|art| with_open_parts(d, l, &drawn, art))))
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

/// Give each fill on the plain copies in `art` that paints only the closed subpaths of its path a path
/// of those, in the place it has among the other fills and strokes.
fn split_closed_fills(d: &mut Document, art: &mut Node) {
    let Some(children) = art.children_mut() else { return };
    let mut out = Vec::with_capacity(children.len());
    for mut c in std::mem::take(children) {
        let closed = |i: &AppearanceItem| i.is_fill() && i.effects().iter().any(|e| e.id == CLOSED_PARTS);
        let path = node_path(&c).and_then(|(path, _)| Some((path.bounds()?, path)));
        let Some((bounds, path)) = path.filter(|_| c.appearance.items.iter().any(closed)) else {
            if matches!(c.kind, NodeKind::Group { .. }) {
                split_closed_fills(d, Arc::make_mut(&mut c));
            }
            out.push(c);
            continue;
        };
        let mut rest = vec![];
        for item in &c.appearance.items {
            if !closed(item) {
                rest.push(item.clone());
                continue;
            }
            if !rest.is_empty() {
                out.push(Arc::new(styled_copy(d, &c, std::mem::take(&mut rest))));
            }
            let Some((shape, _, _, mut fill)) = fill_shape(d, &c, item, &path, bounds) else { continue };
            if let AppearanceItem::Fill(f) = &mut fill {
                f.effects = fill_effects(&c, f);
            }
            out.push(Arc::new(styled_copy(d, &shape, vec![fill])));
        }
        if !rest.is_empty() {
            out.push(Arc::new(styled_copy(d, &c, rest)));
        }
    }
    if let Some(children) = art.children_mut() {
        *children = out;
    }
}

/// `art`, which fills of path `l` became. When Don't Fill Open Paths draws `l` as `drawn`, the fills
/// painted its closed subpaths only: the open ones go below the art as a path with all the fills, which
/// the setting still hides. A fill with geometry effects of its own goes on a path that has them in its
/// outline ([`baked_open_fill`]).
fn with_open_parts(d: &mut Document, l: &Node, drawn: &Node, mut art: Node) -> Node {
    if std::ptr::eq(l, drawn) {
        return art;
    }
    split_closed_fills(d, &mut art);
    clear_open_fills(&mut art);
    let open_parts = |n: &Node| parts(OPEN_PARTS, &node_path(n)?.0).filter(|p| !p.is_empty());
    let from = reshaped(d, l).filter(|n| open_parts(n).is_some()).or_else(|| {
        // Without the effects that close the open subpaths, the others still put them in their place.
        let mut opened = l.clone();
        opened.appearance.effects.retain(|e| !(e.visible && vectorcraft_render::effects::is_geometry(&e.id)) || keeps_open(&e.id));
        reshaped(d, &opened)
    });
    let from = from.as_ref().unwrap_or(l);
    let Some(path) = open_parts(from) else { return art };
    let mut look = Appearance { items: from.appearance.items.clone(), ..Default::default() };
    if let Some(b) = from.geometric_bounds() {
        look.pin_gradients(b);
    }
    let fills: Vec<_> = look.items.iter().enumerate().filter(|(_, i)| i.is_fill() && i.visible() && !i.paint().is_none()).collect();
    if fills.is_empty() {
        return art;
    }
    let open = with_path(from, path);
    let mut below = vec![];
    for fills in fills.chunk_by(|(_, a), (_, b)| !shapes_fill(a) && !shapes_fill(b)) {
        if let [(index, _)] = fills
            && let Some(baked) = baked_open_fill(d, from, &look.items, *index)
        {
            below.push(baked);
            continue;
        }
        // The copy gets an id of its own, and Random goes by the id.
        let mut open = styled_copy(d, &open, fills.iter().map(|(_, fill)| (*fill).clone()).collect());
        let id = std::mem::replace(&mut open.id, from.id);
        settle_own(&mut open);
        open.id = id;
        open.set_clipping_path(false);
        below.push(open);
    }
    // The transparency, opacity mask, effects and states of `l`, which `assemble` gave the art, go on
    // the group of both.
    let mut group = Node::group(d.alloc_id(), vec![]);
    (group.name, group.visible, group.locked, group.knockout_shape) = (art.name.take(), art.visible, art.locked, art.knockout_shape);
    (art.visible, art.locked, art.knockout_shape) = (true, false, false);
    if l.opacity < 1.0 || l.blend != BlendMode::Normal {
        (group.opacity, group.blend) = (l.opacity, l.blend);
        (art.opacity, art.blend) = (1.0, BlendMode::Normal);
    }
    group.extras_mut().mask = art.extras_mut().mask.take();
    group.appearance.effects = std::mem::take(&mut art.appearance.effects);
    if let Some(children) = group.children_mut() {
        children.extend(below.into_iter().chain([art]).map(Arc::new));
    }
    group
}

/// Has `item` a visible geometry effect?
fn shapes_fill(item: &AppearanceItem) -> bool {
    vectorcraft_render::effects::has_geometry(item.effects())
}

/// The open subpaths of path `from`, which has the fills and strokes `items`, as fill `index` of them
/// paints them, with the geometry effects of the fill, which measure all of `from`, in their outline.
/// `None` when it has none, when one of them closes an open subpath, as the setting does not hide the
/// fill of a closed path, or when one could not be applied in full.
fn baked_open_fill(d: &mut Document, from: &Node, items: &[AppearanceItem], index: usize) -> Option<Node> {
    // A live-effect plug-in is given all the fills and strokes, and told which one it is on. This
    // hidden effect tells the art of the fill from that of the others.
    const MARK: &str = "expand.openFill";
    let mut items = items.to_vec();
    let fill = items.get_mut(index).filter(|item| shapes_fill(item))?.effects_mut();
    fill.insert(0, vectorcraft_doc::Effect { id: OPEN_PARTS.into(), params: Value::Null, visible: true });
    fill.push(vectorcraft_doc::Effect { id: MARK.into(), params: Value::Null, visible: false });
    let plain = with_path(from, node_path(from)?.0);
    let mut own = styled_copy(d, &plain, items);
    own.set_clipping_path(false);
    // The effects go by the id of the path.
    own.id = from.id;
    let mut baked = vectorcraft_render::effects::try_whole_effects(|| vectorcraft_render::effects::bake_whole_appearance(Some(&*d), &own)).ok()??;
    fn keep_marked(n: &mut Node) -> bool {
        if !matches!(n.kind, NodeKind::Compound { .. })
            && let Some(children) = n.children_mut()
        {
            children.retain_mut(|c| keep_marked(Arc::make_mut(c)));
            return !children.is_empty();
        }
        n.appearance.items.retain(|i| i.effects().iter().any(|e| e.id == MARK));
        for item in &mut n.appearance.items {
            item.effects_mut().retain(|e| e.id != MARK);
        }
        !n.appearance.items.is_empty()
    }
    if !keep_marked(&mut baked) {
        return None;
    }
    let mut outlines = vec![];
    baked.walk(&mut |n| outlines.extend(node_path(n).map(|(path, _)| path)));
    if outlines.is_empty() || outlines.iter().flat_map(|path| &path.subpaths).any(|sp| sp.closed) {
        return None;
    }
    clear_open_fills(&mut baked);
    Some(d.reid(&Node { knockout: vectorcraft_doc::Knockout::Off, ..baked }))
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

/// Replace every pattern fill of the selected paths by the tiles it paints (see [`expand_patterns`]).
/// A path whose geometry effects could not be applied in full stays as it is, and `left` is set.
fn expand_pattern_fills(s: &mut Session, left: &mut bool) -> Result<()> {
    let roots = selected_roots(s)?;
    s.edit("Expand", |d, sel| {
        let (mut ids, mut changed) = (vec![], 0);
        for r in &roots {
            let (id, n) = replace_leaves(d, *r, |d, l| {
                let drawn = d.leaf_with_open_fills_hidden(l);
                let own_fill = drawn.appearance.items.iter().any(|i| pattern_fill(d, i).is_some());
                Ok(with_whole_effects(left, own_fill, || expand_patterns(d, &drawn).map(|art| with_open_parts(d, l, &drawn, art))))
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

/// Path `l` with each pattern fill turned into the tiles it paints over the box of the outline it
/// fills, in a clip group shaped like that outline with the fill's opacity, blend mode and effects
/// other than geometry effects, in appearance order: the other items stay on plain copies of the
/// path. The path's geometry effects ([`reshaped`]) and each fill's own ([`fill_shape`]) shape
/// that outline first, as on the canvas. The tiles are drawn as the canvas draws them
/// (`pattern_tiles` in vectorcraft-flatten). A pattern fill that lays no tile there stays. `None` when no pattern fill
/// lays a tile.
fn expand_patterns(d: &mut Document, l: &Node) -> Option<Node> {
    expand_patterns_where(d, l, |_, _| true, usize::MAX)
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
/// ([`vectorcraft_color::Gradient::padded_within`]), a conic one with its stops repeated around the
/// turn ([`vectorcraft_color::Gradient::unrolled_within`]); others as they are. With it, for the repeated
/// stops, where along the vector (0 to 1) their first run starts and how many runs lie evenly from
/// there to 1. `None` when the box needs more runs than are written
/// ([`vectorcraft_color::Padded::capped`]): the gradient stays.
fn padded_on(g: &GradientPaint, bounds: Rect) -> Option<(std::borrow::Cow<'_, GradientPaint>, Runs)> {
    use std::borrow::Cow;
    if !g.gradient.is_spread() {
        return Some((Cow::Borrowed(g), None));
    }
    let geom = g.resolve(bounds);
    // Expand paints the colors alone. Without links to swatches, any two stops mix as one stop, so
    // the runs keep the curve of Smooth midpoints between two swatches.
    let stops = g.gradient.stops.iter().map(|s| GradientStop { swatch: None, ..s.clone() }).collect();
    let colors = Gradient { stops, ..g.gradient.clone() };
    // Its colors are taken as `sample_keep_model` mixes them, on the curves of its midpoints too.
    let most = vectorcraft_color::gradient::MAX_SPREAD_STOPS;
    match colors.padded_within(&geom, bounds, most) {
        Some(p) if p.capped => None,
        Some(p) => {
            let runs = Some((p.first, p.runs));
            Some((Cow::Owned(GradientPaint { gradient: p.gradient, geom: Some(p.geom), angle: p.geom.angle_deg(), ..g.clone() }), runs))
        }
        None => {
            let runs = Some((0.0, g.gradient.repeat_count() as usize));
            Some((Cow::Owned(GradientPaint { gradient: colors.unrolled_within(most).into_owned(), geom: Some(geom), ..g.clone() }), runs))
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
/// stop between them (in its own colour, so coincident stops keep a sharp edge) and the stops every
/// midpoint off the centre adds ([`vectorcraft_color::MidpointCurve::stops_between`]), as
/// (parameter, colour, opacity) in order, with more between them where they are over `max_gap`
/// apart. The colour is linear in display RGB between neighbours, as the canvas draws it.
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
    let curve = g.painted_midpoints();
    for (i, s) in g.stops.iter().enumerate() {
        let o = s.offset as f64;
        if o > t0 && o < t1 {
            v.push((o, (s.color, s.opacity)));
        }
        if let Some(n) = g.stops.get(i + 1).filter(|_| classic) {
            v.extend(curve.stops_between(s, n).into_iter().map(|(t, _)| f64::from(t)).filter(|t| *t > t0 && *t < t1).map(at));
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

#[cfg(test)]
mod warning_tests {
    use super::{AppearanceExpansion, FILLS_LEFT, NodeId, WRAPS_DROPPED, add_fills_warning, json, warn_dropped};
    use crate::cmd::patterncmds::report_linked_sampled_symbols;

    #[test]
    fn expand_lists_each_warning_with_dropped_wrap_options() {
        let mut reply = json!({});
        report_linked_sampled_symbols(&mut reply, &[NodeId(1)]);
        let linked = reply["warning"].as_str().unwrap().to_owned();
        AppearanceExpansion::Warning { warning: json!(WRAPS_DROPPED), details: vec![json!(WRAPS_DROPPED)] }.add_warning(&mut reply);
        add_fills_warning(&mut reply);
        warn_dropped(&mut reply, true);
        assert_eq!(reply["warning"], json!(format!("{WRAPS_DROPPED}; {linked}; {FILLS_LEFT}")));
        assert_eq!(reply["warningDetails"], json!([WRAPS_DROPPED, linked, FILLS_LEFT]));
    }
}
