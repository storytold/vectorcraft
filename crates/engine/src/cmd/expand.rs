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
mod undone;

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use craft_geom::kurbo::PathEl;
use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, SubPath, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_color::cms::Cms;
use vectorcraft_color::freeform::spread_scale;
use vectorcraft_color::gradient::RunColors;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::appearance::{AppearanceItem, FillLayer};
use vectorcraft_doc::inks::ink_amount;
use vectorcraft_doc::live::{EnvelopeSource, GradientMesh, MeshPoint, envelope_source, is_live, keep_envelope_source};
use vectorcraft_doc::open_fills::{CLOSED_PARTS, OPEN_PARTS, clear_open_fills, joins_members, keeps_open, parts};
use vectorcraft_doc::random_transform::settle_own;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, Symbol, TextObject};
use vectorcraft_flatten::expand::{
    Definitions, PatternsKept, draws_pieces, drop_live_except, expand_drawn, expand_patterns_where, expanded_image, fill_effects, image_at,
    item_images, only_shapes, pattern_fill, placing_images, unexpanded_copy, with_path,
};
pub(super) use vectorcraft_flatten::expand::{bake_seeded, clear_own_paint, discard_own_paint, drop_unused_paint, refuse_painted};
pub(crate) use vectorcraft_flatten::expand::{expand_transparent_image_patterns, fill_shape, has_seeded, reshaped};
#[cfg(test)]
pub(crate) use vectorcraft_flatten::expand::{expand_transparent_image_patterns_within, fresh_ids, has_transparent_image_patterns};
use vectorcraft_flatten::gradient_inks::{
    InkLayers, InkNotes, InkParts, Painted, flat_paint, ink_layers_in, is_flat_mix, note_inks, note_missing_links, note_unlinked, noting_inks,
    print_same_inks, printed_links, prints_both, settle_links, stacked, unprinted_paint,
};
use vectorcraft_flatten::outline::{compound_shape_path, stand_in};
use vectorcraft_flatten::symbols::MAX_EXPAND_NODES;

use super::brushsym::InstanceClip;
use super::dimension::EndedLink;
use super::edit::selected_roots;
use super::effectcmd::{
    EFFECT_INCOMPLETE, EFFECTS_LEFT, EffectObjects, FACES_LEFT, OperationsAround, PATTERN_NESTING_LIMIT, PATTERNS_LEFT, RASTER_EFFECTS_LEFT,
    SHAPES_LEFT, STROKE_TOO_COMPLEX, STROKES_LEFT,
};
use super::faces::{KeptFaces, KeptShapes, Unexpanded};
use super::intertwine::{Arrivals, fit_expanded_wraps};
use super::menucmds::squash;
use super::object::as_clipping_path;
use super::pathops::{assemble, node_path, outlinable, outline_stroke_except, replace_leaves, styled_copy, with_transparency, with_trim_param};
use super::place::document::Passes;
use super::textwrap_results::{WRAPS_DROPPED, append_warning, fit_made_wraps, note_dropped, warn_dropped, with_dropped};
use super::{CommandSpec, EngineError, Result, Session, bad, cmd, has_selection, number_or, switch_or, text_param};

use own_paint::{Kept, Step};
pub(super) use own_paint::{LEFT_AS_THEY_ARE, before_breaking, before_changing, before_expanding, report_left_because};
use undone::Undone;
pub(super) use vectorcraft_flatten::own_paint::{PaintScope, before_steps};
use vectorcraft_flatten::own_paint::{holds_live_effect, is_clipped_repeater, paints_members};
use vectorcraft_render::effects::PlacedImage;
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
            "{trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry), object?: true (symbol instances without effects (their fills' and strokes' included) and not in perspective → their art, as Break Link to Symbol places it (the instances that art holds stay instances, and so does an instance that is a clipping path or in one, where it adds nothing to the region: one in an envelope there stays undistorted, and a repeat's copies with sampled colors stay linked), type → outlines (its own fills and strokes on paths of its whole outline, which Fill and Stroke expand; Expand fails and changes nothing if a perspective type object's geometry effects are too complex to apply in full or their plug-in fails, is missing or is turned off, or if the art of an inline graphic they reshape can't be made in full), live shapes → paths, effects baked, blends → groups of their steps, including blends inside generated steps (too many generated objects fail the entire Expand), repeats → groups of their instances, Intertwine groups → groups of their objects and of the parts drawn over the others (clip groups), gradient meshes → groups of flat-colored pieces in their place (as object.mesh.expand), envelopes → their distorted content, placed documents → editable copies of their art, as placing the file without link gives, its symbols, patterns, swatches, graph designs and images joining the document (in a clipping path, clipped to their frames, by which the path keeps clipping; a blend that holds placed documents → its steps first, so each step is a copy placed as the canvas draws it, the strokes, effects, pattern tiles and opacity masks in the art of its symbols included. A symbol whose art changes for the copies' sizes, turns or places joins as several definitions; Expand fails and changes nothing past 4,096 of them (1024 when all the copies have one place, turn and size, and for the copies outside the art of symbol instances when those do) besides one for each symbol of the file, or past the size limits for placing a file's symbols). Expand fails and changes nothing if that, or the tiles of a pattern fill, puts an object that object.intertwine.make refuses in an Intertwine group that stays one (the repeats and Intertwine groups in the art of placed documents and symbol instances become plain groups first). With Object on and Stroke off, Expand fails if a stroke too complex to outline or a geometry effect that can't be applied in full stops Expand Appearance and no other step changes the art. Expand fails and changes nothing if an envelope's content has a geometry effect that can't be applied in full), fill?: true (gradient fills → `gradient` art, pattern fills → their tiles in a clip group shaped like the object. A pattern fill stays a pattern fill, with a warning, or an error when nothing else changes, when it needs more than 250,000 tile positions, or tiles too far from the pattern's origin to number, when its tiles would hold more than 10,000,000 objects, path and mesh points and bytes of text, with the art of their opacity masks, or when some art in its tiles can't be expanded: a symbol instance in a pattern that is scaled, turned, flipped or skewed, an effect that can't be placed that way or made into paths, or a stroke that is too complex to outline. A path whose geometry effects can't be applied in full, or whose copies would expand to more than 4,000,000 objects, keeps its gradient and pattern fills, with a warning, or an error when nothing else changes. A path in a compound shape keeps them too: the compound shape does not paint them. A fill that Don't Fill Open Paths hides stays a fill, on a path of the open subpaths when the path has closed ones too), stroke?: true (strokes → filled outlines, the stroked paths that baking effects leaves included; with Stroke on, Expand fails and changes nothing if a path's stroke is too complex to outline or a geometry effect on a path with strokes can't be applied in full), gradient?: \"objects\" (default: `steps` solid strips, concentric ellipses for radial gradients, wedges around the center for conic ones, nested squares for diamond ones) | \"mesh\" (a gradient mesh); both in a clip group shaped like the object (freeform gradients always become a mesh shaped like it), steps?: 1..1000 (255; a gradient that repeats or reflects gets the same whole number of them in each run, at least one, so a run starts on an object's edge; one that needs more than 256 runs across the box stays a gradient)} one undo step; a dimension whose art an option changes becomes a plain group of its art, except one selected with art it measures, directly or in groups without fills, strokes or effects of their own: its lines and label stay as they are, and if the new art no longer fits its link it stays where it was, no longer linked. Transform copies of a path stay on one path when a later effect reshapes them together. The art looks as before: where the fills and strokes of a group or layer would paint other shapes once Object expands what it holds, they become paths among its members first; when they can't (the group is not selected, or its effects reshape its members), those objects stay live, listed in `leftLive`, and Expand fails when nothing else changes. An envelope that stays for that keeps its contents too, unless a step made art of its effects or of those of a group around it. What is in a group or layer with a visible Pathfinder effect other than Trap, or with a visible Vector Bevel, keeps its strokes and its gradient and pattern fills while that effect stays live, and the objects that effect.expandAppearance leaves for it stay as they are. If the art from expanding effects, type, gradient fills or pattern fills would nest objects too deep or reach past the canvas, Expand undoes that whole step for every selected object and still runs the other steps. Expand gives the reason as a warning, or as the error when nothing else changes (the first reason of several); Expand fails and changes nothing when that is so for the outlines of a perspective type object with geometry effects. They become paths for the strokes that Stroke outlines as well, as object.path.outlineStroke says, and a path that keeps its strokes for that is listed too → {ids, linkedSampledSymbols?, leftLive?, warning? (a stroke outline was too complex to trim, from Expand Appearance, objects, type, fills or strokes left because the faces of a 3D effect around them would change, objects, fills or strokes left because what a Pathfinder or Vector Bevel effect around them draws would change, effects, type or fills left because their art would nest too deep or reach past the canvas, fills left because a geometry effect could not be applied in full, pattern fills left because of their tiles, sampled symbol copies stayed linked, the art of a placed document nested too deep and was merged or left out, a stroke of an unevenly scaled one was too complex to outline and took the mean scale, a blend of one stayed live and takes new random values for its Transform effects, objects stayed live, or the new art lost text wrap options because wrapping text around it would take too much work), warningDetails? (the same warnings as separate strings in order)}",
            has_selection,
            expand
        ),
        cmd!(
            query "object.expand.info",
            "Expand Options",
            [],
            None,
            "{} what each Expand option would change in the selection → {object, fill, stroke, gradient, appearance, symbolArt?: {fill, stroke, gradient}} (true: something to expand; gradient: a gradient fill that Fill expands (in type, on the outline Object makes of a character, or of the whole type for the type object's own fills), which Expand Gradient To applies to; for a path or compound shape with an effect that paints its pieces, such as some live-effect plug-ins, fill and gradient go by the fills of the pieces, and are false when the effect can't be applied in full; appearance: appearance attributes Expand Appearance expands first, for which Object › Expand… is dimmed in the menus, as it is when object, fill and stroke are all false; the objects, type, fills and strokes that Expand leaves as they are to keep the faces of a 3D effect around the selection, or what a Pathfinder or Vector Bevel effect around it draws, do not count, nor do the symbol instances, placed documents, blends, Repeats, Intertwine groups, envelopes, type and strokes that it leaves because a fill or stroke of a group around them stays; symbolArt, when the selection holds symbol instances that Object expands, or when a group whose own fills and strokes it turns into paths adds a stroke, a gradient fill or a pattern fill that nothing else in the selection has: true when only their art or that group holds it, which Fill and Stroke reach only with Object on), strokeArt?: {fill, gradient} (present when a compound shape with a stroke has a gradient or pattern fill, of its own or in those pieces, that nothing else in the selection has: Fill expands it only with Stroke on, which makes the shape a path)",
            has_selection,
            |s, _| {
                let roots = selected_roots(s)?;
                let d = super::dimension::without_kept(&s.doc()?.doc, &roots);
                let mut e = Expandable::measured(&d, &roots, false);
                e.add_group_paint(&d, &roots);
                let mut info =
                    json!({"object": e.object(), "fill": e.fill, "stroke": e.stroke, "gradient": e.gradient, "appearance": has_appearance(s)});
                if e.symbols || e.symbol_art.contains(&true) {
                    let [fill, stroke, gradient] = e.symbol_art;
                    info["symbolArt"] = json!({"fill": fill, "stroke": stroke, "gradient": gradient});
                }
                if e.fills_of_stroked {
                    let mut others = Expandable::measured(&d, &roots, true);
                    others.add_group_paint(&d, &roots);
                    let (fill, gradient) = (e.fill && !others.fill, e.gradient && !others.gradient);
                    if fill || gradient {
                        info["strokeArt"] = json!({"fill": fill, "gradient": gradient});
                    }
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

/// The error when the copies of placed documents are past the limit on what Expand makes for the clipboard.
pub(super) const TOO_MANY_PLACED_OBJECTS: &str = "Expand: the placed documents would make too many objects";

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
    let d = super::dimension::without_kept(&st.doc, &roots);
    let e = Expandable::default().reached(&d, &roots, true);
    // The menus ask often, so live-effect plug-ins run only when nothing else answers.
    e.object() || e.fill || e.stroke || (e.unmeasured && Expandable::holds_fill(&d, &roots))
}

/// Every placed document in `roots` of `d` (at any depth) replaced by an editable copy of the art it
/// shows, keeping its id and place; the resources the art uses join `d` (a name `d` uses for
/// something else gets a free variant). Random Transform effects in that art stay as the
/// canvas shows them. A blend that holds one becomes a group of its steps first, so
/// the steps between placed documents are placed as the canvas draws them. Adds the ids of those
/// groups to `expanded_blends`. The objects of the blends and the copies of placed documents in
/// all groups in `expanded_blends` are taken from `left` ([`super::live::expand_blends`]). The
/// limits on fitting the symbols of a file are for all the calls with `passes` together. When
/// `passes` discards paint, the copies of all placed documents are taken from `left`, and it is an
/// error when the art makes a painted group around a placed document, in the steps too, paint other
/// shapes. Otherwise such paint in the steps becomes art, and the blends
/// and placed documents that `passes` keeps stay as they are, with those in the steps that have to
/// ([`own_paint::before_placed`]). Returns the symbol instances in the blends this call expands, which
/// stay instances as those of other blends do.
pub(crate) fn expand_placed_under(
    d: &mut Document,
    roots: &[NodeId],
    left: &mut usize,
    expanded_blends: &mut HashSet<NodeId>,
    passes: &mut Passes,
) -> Result<HashSet<NodeId>> {
    let placed_in = |n: &Node| ids_in(n, own_paint::is_placed);
    let discard_paint = passes.discard_paint;
    let kept = (!discard_paint).then_some(&passes.kept);
    let blends = super::live::expand_blends(d, roots, left, kept, |n| !placed_in(n).is_empty())?;
    expanded_blends.extend(blends.iter().copied());
    if !blends.is_empty() {
        // The next lookup caches the places of all the steps together.
        d.drop_lookup_cache();
        if !discard_paint {
            passes.kept = own_paint::before_placed(d, roots, left)?;
        }
    }
    let painted = if discard_paint { Some(GroupShapes::around_placed(d, roots)?) } else { None };
    let in_blends: HashSet<NodeId> = expanded_blends.iter().filter_map(|id| d.node(*id)).flat_map(placed_in).collect();
    let mut ids: Vec<NodeId> = roots.iter().filter_map(|r| d.node(*r)).flat_map(placed_in).collect();
    ids.retain(|id| !passes.kept.contains(id));
    super::place::document::expand_all(d, &ids, passes, C, |id, added| {
        let in_blend = in_blends.contains(&id);
        if discard_paint || in_blend {
            *left = left.checked_sub(added).ok_or_else(|| {
                let message = if in_blend { super::live::TOO_MANY_BLEND_OBJECTS } else { TOO_MANY_PLACED_OBJECTS };
                EngineError::Other(message.into())
            })?;
        }
        Ok(())
    })?;
    if let Some(painted) = painted {
        painted.check(d)?;
    }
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

/// Which fills of the pieces that effects paint [`Expandable`] looks for. Finding them can run plug-ins.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum PaintedFills {
    /// None: [`Expandable::unmeasured`] is set instead.
    #[default]
    Skipped,
    /// Any fill that Fill expands. Once one is found, no more effects run.
    Any,
    /// Gradient fills too. Once one is found, no more effects run.
    All,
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
    /// A compound shape has a fill that expands only once Stroke makes the shape a path.
    fills_of_stroked: bool,
    /// Leave those fills out: what Expand reaches with Stroke off.
    without_stroke: bool,
    /// The fills to find of the pieces that effects paint ([`painted_fills`], [`compound_painted_fills`]).
    painted: PaintedFills,
    /// A path or compound shape has an effect that paints its pieces, and `fill` and `gradient` leave
    /// them out. Not set for one in the art of a symbol instance, which gives Object something to expand.
    unmeasured: bool,
    /// What is left out because it stays as it is, for a 3D, Pathfinder or Vector Bevel effect around it or the
    /// paint of a group.
    unexpanded: Unexpanded,
}

impl Expandable {
    /// What `roots` hold, with [`Self::unmeasured`] set instead of effects run for the pieces they paint.
    fn of(d: &Document, roots: &[NodeId]) -> Self {
        Self::default().reached(d, roots, false)
    }

    /// What `roots` hold and Expand does not leave as it is, the fills of the pieces that effects paint
    /// included. With `without_stroke`, only the fills that Fill expands with Stroke off.
    fn measured(d: &Document, roots: &[NodeId], without_stroke: bool) -> Self {
        Self { without_stroke, painted: PaintedFills::All, ..Self::default() }.reached(d, roots, true)
    }

    /// Whether `roots` hold a fill that Fill expands, the fills of the pieces that effects paint included.
    fn holds_fill(d: &Document, roots: &[NodeId]) -> bool {
        Self { painted: PaintedFills::Any, ..Self::default() }.reached(d, roots, true).fill
    }

    /// Adds what `roots` hold to an empty `self`. `keep` leaves out what stays as it is for the 3D, Pathfinder and
    /// Vector Bevel effects around it ([`Unexpanded`]), and what stays because the paint of a group around it does
    /// ([`own_paint::left_as_they_are`], [`own_paint::leave_painted`]).
    fn reached(self, d: &Document, roots: &[NodeId], keep: bool) -> Self {
        let mut effects = keep.then(|| (KeptFaces::default(), OperationsAround::default()));
        let baked = || Self::of(d, roots).effects;
        let mut unexpanded = effects.as_mut().map(|(faces, shapes)| Unexpanded::under(d, roots, (faces, shapes), baked)).unwrap_or_default();
        if keep {
            own_paint::leave_painted(d, roots, &mut unexpanded);
        }
        let (without_stroke, painted) = (self.without_stroke, self.painted);
        let mut e = Self { unexpanded, ..self };
        let drawn = super::effectcmd::DrawnFills::of(d);
        for n in roots.iter().filter_map(|r| d.node(*r)) {
            e.add(d, &drawn, n, only_shapes(d, n));
            e.effects |= super::effectcmd::clipping_expandable_at(&drawn, n.id);
        }
        let mut kept = std::mem::take(&mut e.unexpanded.live);
        if keep {
            kept.extend(own_paint::left_as_they_are(d, roots));
        }
        if !kept.is_empty() {
            e.leave(d, roots, &kept);
        }
        let own = [e.fill, e.stroke, e.gradient];
        // The Fill and Stroke options also reach the art of the symbol instances that Object
        // expands: a dynamic instance's art with its own changes, and each other symbol's art
        // once per compound membership state and effects around the instance, which tell what stays.
        let mut instances = super::brushsym::expandable_instances(d, roots);
        instances.retain(|id| !kept.contains(id));
        e.symbols = !instances.is_empty();
        let mut seen = HashSet::new();
        for inst in instances.iter().filter_map(|id| d.node(*id)) {
            let NodeKind::SymbolInstance { symbol, .. } = &inst.kind else { continue };
            let Some(sym) = d.symbols.iter().find(|s| &s.name == symbol) else { continue };
            let inside = only_shapes(d, inst);
            let around = effects.as_mut().map(|(faces, shapes)| (faces.effects_around(d, inst.id), shapes.take(d, inst.id)));
            let dynamic = !inst.extras().symbol_overrides.is_empty();
            if !dynamic && !seen.insert((symbol, inside, around)) {
                continue;
            }
            let art = if dynamic { Cow::Owned(vectorcraft_doc::symbol_overrides::dynamic_art(&sym.art, inst)) } else { Cow::Borrowed(&*sym.art) };
            let unexpanded = effects.as_mut().map(|(faces, shapes)| Unexpanded::in_art(d, &art, inst.id, (faces, shapes))).unwrap_or_default();
            let mut a = Self { without_stroke, painted, unexpanded, ..Self::default() };
            a.add(d, &drawn, &art, inside);
            e.fill |= a.fill;
            e.gradient |= a.gradient;
            e.stroke |= a.stroke;
            e.fills_of_stroked |= a.fills_of_stroked;
        }
        e.symbol_art = [e.fill && !own[0], e.stroke && !own[1], e.gradient && !own[2]];
        e
    }

    /// Adds what `n` and the nodes under it hold. `drawn` is of `d`. `inside`: a compound path or shape
    /// around `n` paints its area ([`only_shapes`]).
    fn add(&mut self, d: &Document, drawn: &super::effectcmd::DrawnFills, n: &Node, inside: bool) {
        let e = self;
        let mut members = HashSet::new();
        n.walk(&mut |c| {
            if vectorcraft_doc::owns_members_appearance(c) && !members.contains(&c.id) {
                c.children().into_iter().flatten().for_each(|m| m.walk(&mut |m| _ = members.insert(m.id)));
            }
        });
        // The members that a Pathfinder operation joins fill their open paths. A symbol's art is not
        // in the document's layers, so they are found from `n`.
        let mut joined = HashSet::new();
        if d.setup.dont_fill_open_paths {
            n.walk(&mut |g| {
                if joins_members(Some(d), g) {
                    g.walk(&mut |m| {
                        joined.insert(m.id);
                    });
                }
            });
        }
        let left = super::effectcmd::left_unseen(drawn, n);
        n.walk(&mut |c| {
            let shape = matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
            if e.unexpanded.live.contains(&c.id) {
                return;
            }
            e.blends |= matches!(c.kind, NodeKind::Blend { .. });
            e.placed |= matches!(c.kind, NodeKind::PlacedDocument(_));
            e.repeats |= matches!(c.kind, NodeKind::Repeat(_));
            e.intertwines |= matches!(c.kind, NodeKind::Intertwine { .. });
            if e.unexpanded.whole.contains(&c.id) {
                return;
            }
            e.text |= matches!(c.kind, NodeKind::Text(_));
            e.live |= is_live_shape(c);
            e.effects |= !left.contains(&c.id) && (!c.appearance.effects.is_empty() || super::effectcmd::clipping_child_expandable(c));
            e.envelope |= matches!(c.kind, NodeKind::Envelope { .. });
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
            e.stroke |= !e.unexpanded.strokes.contains(&c.id)
                && match &c.kind {
                    NodeKind::Text(t) => (own_stroke && whole.is_some()) || t.runs.iter().any(|r| r.style.has_stroke()),
                    // A compound path or shape strokes its area, and none of its members' strokes paint.
                    _ => own_stroke && !members.contains(&c.id) && (shape || c.is_compound_shape()),
                };
            if inside || members.contains(&c.id) || e.unexpanded.fills.contains(&c.id) {
                return;
            }
            // Expand Appearance makes a path with the shape's own fills of a compound shape with effects, and
            // Stroke of one with a stroke.
            let baked = c.appearance.effects.iter().any(|e| e.visible);
            if c.is_compound_shape() && (baked || (own_stroke && !e.without_stroke)) {
                e.fills_of_stroked |= !baked;
                if vectorcraft_render::effects::painting_plugin_draws(c) {
                    e.add_painted(|| compound_painted_fills(d, c, baked));
                } else {
                    e.gradient = e.gradient || (own_gradient && compound_gradient_expands(d, c));
                    e.fill |= own_pattern;
                }
            }
            if shape && vectorcraft_render::effects::has_painted_effects(&drawn) {
                e.add_painted(|| painted_fills(d, &drawn));
                return;
            }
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

    /// Adds the fills that `find` finds of the pieces that the effects of an object paint. `find` runs
    /// those effects, so it is not called once nothing is left to add.
    fn add_painted(&mut self, find: impl FnOnce() -> PieceFills) {
        let whole = match self.painted {
            PaintedFills::Skipped => {
                self.unmeasured = true;
                return;
            }
            PaintedFills::Any => self.fill,
            PaintedFills::All => self.gradient,
        };
        if whole {
            return;
        }
        let found = find();
        self.fill |= found.fill;
        self.gradient |= found.gradient;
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

/// Whether Expand Appearance produces a path with a gradient fill that Fill expands.
fn compound_gradient_expands(d: &Document, n: &Node) -> bool {
    use vectorcraft_render::effects::{drawing_three_d_members, evaluate_container, try_whole_effects};

    try_whole_effects(|| {
        let Some(art) = drawing_three_d_members(false, || evaluate_container(Some(d), n)) else { return false };
        let mut any = false;
        art.walk(&mut |c| {
            any = any || (matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !c.is_ruler_guide() && gradient_expands(d, c));
        });
        any
    })
    .unwrap_or(false)
}

/// The gradient of a visible gradient fill. One that only holds a color of a spot ink with process inks
/// ([`flat_paint`]) counts as a solid color.
fn gradient_fill(i: &AppearanceItem) -> Option<(&FillLayer, &GradientPaint)> {
    match i {
        AppearanceItem::Fill(f) if f.visible => match &f.paint {
            Paint::Gradient(g) if !is_flat_mix(&g.gradient) => Some((f, g)),
            _ => None,
        },
        _ => None,
    }
}

/// Whether path `l` has a gradient fill that Fill expands ([`expand_fills`]): one that repeats or
/// reflects stays a gradient when its box needs more runs than are written ([`padded_on`]). For a
/// path drawn through art of separate objects, whether an object of that art has one
/// ([`expand_drawn`]).
fn gradient_expands(d: &Document, l: &Node) -> bool {
    if vectorcraft_render::effects::has_painted_effects(l) {
        return painted_fills(d, l).gradient;
    }
    if !l.appearance.items.iter().any(|i| gradient_fill(i).is_some()) {
        return false;
    }
    // Only a gradient that repeats or reflects depends on the box it is painted in.
    let spread = l.appearance.items.iter().filter_map(gradient_fill).any(|(_, g)| g.gradient.is_spread());
    if spread && draws_pieces(l) { drawn_fills(d, l).gradient } else { piece_gradient_expands(d, l) }
}

/// Which fills Fill expands in the art of a path drawn through art of separate objects.
#[derive(Clone, Copy, Default)]
struct PieceFills {
    /// A gradient or pattern fill.
    fill: bool,
    /// A gradient fill.
    gradient: bool,
}

impl PieceFills {
    /// Adds the fills of `other`.
    fn add(&mut self, other: Self) {
        self.fill |= other.fill;
        self.gradient |= other.gradient;
    }
}

/// [`drawn_fills`] of a path whose effects paint its pieces
/// ([`has_painted_effects`](vectorcraft_render::effects::has_painted_effects)), whatever fills the path
/// has of its own. When an effect, or the outline of a stroke one makes, can't be made in full, Fill
/// expands none of them, as the path keeps its fills ([`with_whole_effects`]).
fn painted_fills(d: &Document, l: &Node) -> PieceFills {
    use vectorcraft_render::effects::{try_live_outlines, try_whole_effects};
    match try_live_outlines(|| try_whole_effects(|| drawn_fills(d, l))) {
        Ok(Ok(found)) => found,
        _ => PieceFills::default(),
    }
}

/// The fills that Fill expands in the art the canvas draws for compound shape `n` with effects that paint
/// their pieces ([`painting_plugin_draws`](vectorcraft_render::effects::painting_plugin_draws)), its own or
/// on its fills and strokes: the fills of those pieces, and the shape's own where no such effect takes
/// them. A shape without effects of its own is measured as the path that Stroke makes of it, and one with
/// (`baked`) as the art that Object makes. None when an effect, or the outline of a stroke one makes,
/// can't be made in full, as for [`painted_fills`].
fn compound_painted_fills(d: &Document, n: &Node, baked: bool) -> PieceFills {
    use vectorcraft_render::effects::{drawing_three_d_members, evaluate_container, has_painted_effects, try_live_outlines, try_whole_effects};
    fn add(d: &Document, n: &Node, found: &mut PieceFills) {
        if n.is_ruler_guide() {
            return;
        }
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            // The area with one of the shape's fills or strokes, which keeps the effects of its own. All of
            // them run, as one that can't be applied in full keeps the whole shape.
            let pieces = has_painted_effects(n) || draws_pieces(n);
            found.add(if pieces { drawn_fills(d, n) } else { piece_fills(d, n) });
            return;
        }
        n.children().into_iter().flatten().for_each(|c| add(d, c, found));
    }
    if !baked {
        return match try_whole_effects(|| compound_shape_path(d, n)) {
            Ok(Ok(path)) => painted_fills(d, &path),
            _ => PieceFills::default(),
        };
    }
    let find = || {
        let mut found = PieceFills::default();
        if let Some(art) = drawing_three_d_members(false, || evaluate_container(Some(d), n)) {
            add(d, &art, &mut found);
        }
        found
    };
    match try_live_outlines(|| try_whole_effects(find)) {
        Ok(Ok(found)) => found,
        _ => PieceFills::default(),
    }
}

/// The fills that Fill expands of path or compound path `n`, which is not drawn through art of separate
/// objects. None when it has no outline.
fn piece_fills(d: &Document, n: &Node) -> PieceFills {
    if node_path(n).is_none_or(|(path, _)| path.bounds().is_none()) {
        return PieceFills::default();
    }
    let gradient = piece_gradient_expands(d, n);
    PieceFills { fill: gradient || n.appearance.items.iter().any(|i| pattern_fill(d, i).is_some()), gradient }
}

/// The fills that Fill expands in the art the canvas draws for path `l`: those of each path and compound
/// path in it that has an outline, as [`expand_drawn`] takes them. The members of a compound path paint
/// nothing.
fn drawn_fills(d: &Document, l: &Node) -> PieceFills {
    fn add(d: &Document, n: &Node, found: &mut PieceFills) {
        if found.gradient || n.is_ruler_guide() {
            return;
        }
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            found.add(piece_fills(d, n));
            return;
        }
        n.children().into_iter().flatten().for_each(|c| add(d, c, found));
    }
    let mut found = PieceFills::default();
    if let Some(art) = vectorcraft_render::effects::reshape(Some(d), l, None) {
        add(d, &art, &mut found);
    }
    found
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

/// [`gradient_expands`] for a path that is not drawn through art of separate objects ([`expand_piece_fills`]).
fn piece_gradient_expands(d: &Document, l: &Node) -> bool {
    if !l.appearance.items.iter().filter_map(gradient_fill).any(|(_, g)| g.gradient.is_spread()) {
        return l.appearance.items.iter().any(|i| gradient_fill(i).is_some());
    }
    let reshaped = reshaped(d, l);
    let l = reshaped.as_ref().unwrap_or(l);
    let Some((path, _)) = node_path(l) else { return false };
    let Some(bounds) = path.bounds() else { return false };
    l.appearance.items.iter().filter(|i| gradient_fill(i).is_some()).any(|item| {
        fill_shape(d, l, item, &path, bounds).is_some_and(|(_, _, b, moved)| gradient_fill(&moved).is_some_and(|(_, g)| padded_on(d, g, b).is_some()))
    })
}

/// What `expand_painting` runs on a selected object of the document that holds a group with fills or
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
/// their own unused paint, and expansion fails when one shows and the faces of a 3D effect can follow
/// that paint.
#[cfg(feature = "craft-objects")]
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
            || n.children_over_clipping_path().skip(usize::from(n.clips())).any(|c| holds_group_paint(c)))
}

/// Collect IDs of Intertwine groups and Repeats with unused paint outside Blends, each with its scope.
/// `scope` is the scope of `n`.
fn unused_paint_ids(n: &Node, scope: PaintScope, ids: &mut Vec<(NodeId, PaintScope)>) {
    if matches!(n.kind, NodeKind::Intertwine { .. } | NodeKind::Repeat(_))
        && (!n.appearance.items.is_empty() || n.appearance.contents_index.is_some())
    {
        ids.push((n.id, scope));
    }
    if !matches!(n.kind, NodeKind::Blend { .. }) {
        let clip_at = n.clipping_path_index();
        for (i, child) in n.children().into_iter().flatten().enumerate() {
            unused_paint_ids(child, scope.member(n, clip_at == Some(i)), ids);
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
        unused_paint_ids(n, PaintScope::of(doc, n.id), &mut ids);
    }
    if ids.is_empty() {
        return Ok(());
    }
    s.edit("Expand", |d, _| ids.into_iter().try_for_each(|(id, scope)| discard_own_paint(d.node_mut(id).ok_or(EngineError::NoNode(id))?, scope)))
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
    s.edit("Expand", |d, _| {
        let before = d.clone();
        roots.iter().try_for_each(|id| paint(d, *id))?;
        fit_made_wraps(&before, d, roots.iter().copied())
    })?;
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
    // test-lint: allow kept-box `expand_blends` and `expand_all`, which `expand_placed_under` calls, keep the boxes
    let in_blends = s.edit("Expand", |d, _| {
        let before = d.clone();
        let in_blends = expand_placed_under(d, &roots, left, expanded_blends, passes)?;
        fit_expanded_wraps(&before, d, &roots)?;
        Ok(in_blends)
    })?;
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
        let before = d.clone();
        expanded_blends.extend(super::live::expand_blends(d, &roots, left, kept.listed(), |_| true)?);
        fit_expanded_wraps(&before, d, &roots)
    })?;
    *e = Expandable::of(&s.doc()?.doc, &selected_roots(s)?);
    kept.before(s, Step::LiveObjects, e)?;
    paint_selected(s, paint, e)
}

/// Expand Repeats in the selection and record the copies that stay live and the instances that
/// stay linked. Looks again at what the selection holds, `e`: the art of sampled symbols in the copies
/// can add effects, strokes and type to expand, and so can the copies' group paint in Object › Expand.
/// The Repeats of [`own_paint::sampled_repeats_in_envelopes`] are left to their envelopes, in the copies too.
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
    let mut enveloped = own_paint::sampled_repeats_in_envelopes(d, &roots);
    if !enveloped.is_empty() {
        stays.note(&enveloped);
        e.leave(d, &roots, &kept_copies.union(&enveloped).copied().collect());
        if !e.repeats {
            return Ok(vec![]);
        }
    }
    // test-lint: allow kept-box `expand_repeats` keeps the boxes
    let linked = s.edit_with_placed_backdrops("Expand", |d, _, placed| {
        let before = d.clone();
        let linked = super::patterncmds::expand_repeats(d, &roots, placed, (!painting).then_some(&mut kept_copies), &mut enveloped)?;
        fit_expanded_wraps(&before, d, &roots)?;
        Ok(linked)
    })?;
    kept_copies.extend(enveloped);
    stays.note(&kept_copies);
    let d = &s.doc()?.doc;
    *e = Expandable::of(d, &roots);
    e.leave(d, &roots, &kept_copies);
    Ok(linked)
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
    let clip_at = n.clipping_path_index();
    n.children().into_iter().flatten().enumerate().any(|(i, c)| in_group_paint(c, painted && clip_at.is_none_or(|at| at == i), pick))
}

/// Whether, in or at `n`, a group with fills or strokes of its own paints a live object in which another
/// live object has a geometry or 3D effect. The group paints what that effect makes while both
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
    let clip_at = n.clipping_path_index();
    n.children().into_iter().flatten().enumerate().any(|(i, c)| paints_around_effects(c, painted && clip_at.is_none_or(|at| at == i)))
}

/// Whether [`paints_around_effects`] holds for one of `roots`.
pub(super) fn paints_effects_under(d: &Document, roots: &[NodeId]) -> bool {
    roots.iter().filter_map(|id| d.node(*id)).any(|n| paints_around_effects(n, false))
}

/// What the own fills and strokes of a group paint.
struct PaintedShapes {
    group: NodeId,
    /// The shapes, for a group that no other painted group paints.
    shapes: Option<Vec<(PathData, FillRule)>>,
    /// The group's fills and strokes with their gradients placed where they are drawn, for a group with a
    /// gradient that is fitted to the bounds of its members. `None` in it when that place is not known.
    gradients: Option<Option<Appearance>>,
}

/// The [`PaintedShapes`] of some groups.
struct GroupShapes {
    groups: Vec<PaintedShapes>,
    /// How many more paths and anchors the shapes can have, those of all the groups before and after together.
    left: usize,
}

/// Does a fill or stroke that draws have a gradient that is fitted to the bounds of the object?
fn has_fitted_gradient(appearance: &Appearance) -> bool {
    appearance.items.iter().any(|item| vectorcraft_render::effects::draws(item) && matches!(item.paint(), Paint::Gradient(g) if !g.is_placed()))
}

impl GroupShapes {
    /// Those of the groups under `roots` that still have their own fills or strokes and hold a placed
    /// document. An error when a limit leaves some of the shapes out.
    fn around_placed(d: &Document, roots: &[NodeId]) -> Result<Self> {
        let mut before = Self { groups: vec![], left: MAX_EXPAND_NODES };
        for n in roots.iter().filter_map(|id| d.node(*id)) {
            before.collect(d, n, false)?;
        }
        Ok(before)
    }

    /// Records painted groups and returns whether a placed document contributes to ancestor paint.
    fn collect(&mut self, d: &Document, n: &Node, painted: bool) -> Result<bool> {
        if !n.visible {
            return Ok(false);
        }
        if own_paint::is_placed(n) {
            return Ok(true);
        }
        let own = paints_members(n);
        let clipped = matches!(&n.kind, NodeKind::Repeat(spec) if is_clipped_repeater(spec));
        let clip_at = n.clipping_path_index();
        let mut placed = false;
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            let reaches = !clipped && clip_at.is_none_or(|at| at == i);
            let child_placed = self.collect(d, c, reaches && (painted || own))?;
            placed |= reaches && child_placed;
        }
        if placed && own && (!painted || has_fitted_gradient(&n.appearance)) {
            self.groups.push(PaintedShapes::of(d, n, !painted, &mut self.left)?);
        }
        Ok(placed)
    }

    /// An error when one of the groups in `d` paints other shapes now, or has a gradient at another place.
    fn check(self, d: &Document) -> Result<()> {
        let Self { groups, mut left } = self;
        for before in groups {
            let n = d.node(before.group).ok_or(EngineError::NoNode(before.group))?;
            let after = PaintedShapes::of(d, n, before.shapes.is_some(), &mut left)?;
            refuse_painted(!before.same(&after))?;
        }
        Ok(())
    }
}

impl PaintedShapes {
    /// Those of group `n` of `d`, with its shapes when `compare_shapes`, which count against `left`.
    fn of(d: &Document, n: &Node, compare_shapes: bool, left: &mut usize) -> Result<Self> {
        use vectorcraft_doc::live::generation_refusals;

        let refusals = generation_refusals();
        let shapes = if compare_shapes {
            refuse_painted(*left == 0)?;
            let shapes = vectorcraft_render::effects::member_shapes(Some(d), n);
            for (path, _) in &shapes {
                let cost = path.anchor_count().saturating_add(1);
                refuse_painted(cost > *left)?;
                *left -= cost;
            }
            Some(shapes)
        } else {
            None
        };
        let fitted = has_fitted_gradient(&n.appearance);
        let gradients = fitted.then(|| vectorcraft_render::effects::pinned_container_appearance(d, n));
        refuse_painted(generation_refusals() != refusals)?;
        Ok(Self { group: n.id, shapes, gradients })
    }

    /// Do `self` and `other` look the same? Not when the place of a gradient is not known.
    fn same(&self, other: &Self) -> bool {
        let gradients = match (&self.gradients, &other.gradients) {
            (None, None) => true,
            (Some(Some(a)), Some(Some(b))) => a.approx_eq(b),
            _ => false,
        };
        gradients
            && match (&self.shapes, &other.shapes) {
                (None, None) => true,
                (Some(a), Some(b)) => a.len() == b.len() && a.iter().zip(b).all(|((a, ra), (b, rb))| ra == rb && same_path(a, b)),
                _ => false,
            }
    }
}

/// Have `a` and `b` the same segments, but for the rounding of placing them?
fn same_path(a: &PathData, b: &PathData) -> bool {
    let near = |p: Point, q: Point| (p - q).hypot() <= 1e-6 + 64.0 * f64::EPSILON * p.to_vec2().hypot();
    let (a, b) = (a.to_bezpath(), b.to_bezpath());
    a.elements().len() == b.elements().len()
        && a.elements().iter().zip(b.elements()).all(|(a, b)| match (*a, *b) {
            (PathEl::MoveTo(p), PathEl::MoveTo(q)) | (PathEl::LineTo(p), PathEl::LineTo(q)) => near(p, q),
            (PathEl::QuadTo(p1, p2), PathEl::QuadTo(q1, q2)) => near(p1, q1) && near(p2, q2),
            (PathEl::CurveTo(p1, p2, p3), PathEl::CurveTo(q1, q2, q3)) => near(p1, q1) && near(p2, q2) && near(p3, q3),
            (PathEl::ClosePath, PathEl::ClosePath) => true,
            _ => false,
        })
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
    let mut check = SampledPaint { doc: d, checked: HashSet::new(), active: HashSet::new(), left: MAX_EXPAND_NODES as u64 };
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
                    clip: if clipped { scope.clip.clipped_child(false) } else { scope.clip },
                    painted: scope.painted && !clipped,
                    repeat: Some(scope.repeat == Some(true) || spec.samples_colors()),
                };
                spec.drawn_art(Some(self.doc)).iter().any(|c| self.in_art(c, c.visible, copies, depth + 1))
            }
            _ => {
                let painted = scope.painted || paints_members(n);
                let clip_at = n.clipping_path_index();
                let mut members = n.children().into_iter().flatten().enumerate();
                let child_depth = depth + usize::from(scope.repeat.is_some());
                members.any(|(i, c)| {
                    let is_clip = clip_at == Some(i);
                    let child = SampleScope { clip: scope.clip.member(n, is_clip), painted: painted && (clip_at.is_none() || is_clip), ..scope };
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
        let result = with_dropped(|| expand_steps(s, p, paint)).map(|(mut reply, wrap_dropped)| {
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

/// The envelopes around the objects `ids` with the boxes that they map from, inner envelopes first.
fn envelope_boxes(d: &Document, ids: &[NodeId]) -> Vec<(NodeId, EnvelopeSource)> {
    let mut seen = HashSet::new();
    let mut found = vec![];
    for id in ids {
        for (depth, up) in d.ancestry(*id).unwrap_or_default().into_iter().enumerate() {
            if seen.insert(up)
                && let Some(source) = d.node(up).and_then(envelope_source)
            {
                found.push((depth, up, source));
            }
        }
    }
    found.sort_by_key(|(depth, ..)| std::cmp::Reverse(*depth));
    found.into_iter().map(|(_, id, source)| (id, source)).collect()
}

/// Make the envelopes in `boxes` ([`envelope_boxes`]) map their contents from those boxes.
fn keep_boxes(d: &mut Document, boxes: Vec<(NodeId, EnvelopeSource)>) {
    for (id, source) in boxes {
        if let Some(n) = d.node_mut(id) {
            keep_envelope_source(n, Some(source));
        }
    }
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
    let with_art = super::dimension::with_their_art(&before, &roots);
    // The steps keep the boxes that the envelopes around a dimension have without it.
    let boxes = envelope_boxes(&s.doc()?.doc, &with_art);
    if !with_art.is_empty() {
        // test-lint: allow kept-box the envelopes get their boxes back with the dimensions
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
    let unexpanded = s.doc()?.doc.clone();
    // The objects that all the blends may still make.
    let mut left = vectorcraft_doc::live::max_generated();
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
    // below, and the instances it holds stay instances. Those in envelopes expand with them.
    if object && e.symbols {
        stays.before(s, Step::Instances(&in_blends), &mut e)?;
        let roots = selected_roots(s)?;
        refuse_painted(paint.is_some() && paints_around_instances(&s.doc()?.doc, &roots, &in_blends))?;
        in_blends.extend(&stays.now);
        // An edit that expands no instance (too many objects to make, or all of them stay) is undone,
        // and the instances stay as they are.
        let mut expanded = None;
        // test-lint: allow kept-box `expand_instances_under` keeps the boxes
        let r = s.edit("Expand", |d, _| {
            let any = super::brushsym::expand_instances_under(d, &roots, &in_blends)?;
            expanded = Some(any);
            if any { Ok(()) } else { Err(EngineError::Other(NOTHING_TO_EXPAND.into())) }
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
        // test-lint: allow kept-box `expand_intertwines` keeps the boxes
        s.edit("Expand", |d, _| {
            let before = d.clone();
            super::intertwine::expand_intertwines(d, &roots, &stays.now, &expanded_blends, &mut left)?;
            fit_expanded_wraps(&before, d, &roots)
        })?;
        stays.before(s, Step::LiveObjects, &mut e)?;
    }
    // The other blends, including blends in generated steps. Other art in their steps expands below.
    if object && e.blends {
        let roots = selected_roots(s)?;
        // test-lint: allow kept-box `expand_blends` keeps the boxes
        s.edit("Expand", |d, _| {
            let before = d.clone();
            super::live::expand_blends(d, &roots, &mut left, stays.listed(), |_| true)?;
            fit_expanded_wraps(&before, d, &roots)
        })?;
        stays.before(s, Step::LiveObjects, &mut e)?;
    }
    paint_selected(s, paint.as_deref_mut(), &mut e)?;
    // Repeats too: their instances are copies of art that expands below.
    let mut linked = if object && e.repeats { expand_selected_repeats(s, paint.is_some(), &mut e, &mut stays, &mut arrivals)? } else { Vec::new() };
    paint_selected(s, paint, &mut e)?;
    // The dimensions in the art those steps made.
    end_dimension_links(s, &mut ended)?;
    let mut appearance = AppearanceExpansion::NoWarning;
    let mut undone = Undone::default();
    let mut fill_effects = FillEffects::new();
    if object && e.effects {
        // Outline projected type with its own geometry effects before unchecked appearance baking.
        super::typecmd::outline_plane_effects(s)?;
        // The step makes art of the instances with effects, or in perspective, that are left.
        arrivals.push(Arrivals::instances(&s.doc()?.doc, &selected_roots(s)?));
        appearance = AppearanceExpansion::run(s, &mut linked, &mut fill_effects.objects, &mut undone)?;
        // What is left to expand is in the baked art: Expand Appearance leaves strokes strokes
        // (#3089), a group's own as stroked paths among its members, which Stroke outlines below.
        e = Expandable::of(&s.doc()?.doc, &selected_roots(s)?);
    }
    // The envelopes, type and stroked paths that stay because the paint of a group around them does.
    let (mut left_envelopes, mut left_type) = (vec![], vec![]);
    if object && e.envelope && !expand_selected_envelopes(s, &appearance, &fill_effects.objects.held, &mut e, &mut left_envelopes)? {
        return Err(appearance.no_change_error(undone, NOTHING_TO_EXPAND));
    }
    if object && e.live {
        drop_selected_live(s, &left_envelopes, &fill_effects.objects.held)?;
    }
    // Gradient meshes, those in the art the steps above made included. The meshes Fill's Gradient
    // Mesh choice makes below stay meshes. More pieces than `mesh_budget` allows fail Expand as a
    // whole, so the artwork stays as it was.
    let expanded_meshes = if object { super::live::ExpandedMeshes::of_selected(s, &fill_effects.objects.held)? } else { None };
    if object && e.text {
        outline_selected_type(s, &mut e, &mut fill_effects, &left_envelopes, &mut left_type, &mut undone)?;
    }
    let mut left_stroked = vec![];
    let (outlined, stroke_inks) = noting_inks(|| {
        if !stroke || !e.stroke {
            return Ok(());
        }
        outline_stroke_except(s, &json!({}), &mut |d, l| fill_effects.keep_strokes(d, l), &mut left_stroked).map(|_| ())
    });
    if let Err(e) = outlined
        && !super::pathops::is_no_stroked_paths(&e)
    {
        return Err(e);
    }
    let mut brought = BTreeSet::new();
    let mut fill_inks = InkNotes::default();
    if fill {
        if expands_contour_fill(&s.doc()?.doc, &selected_roots(s)?, &left_envelopes, &mut fill_effects) {
            return Err(bad(C, "Contour gradients cannot be expanded to vector objects or gradient meshes. Use Rasterize to bake their appearance."));
        }
        // A step that is undone changes no inks.
        let mut noting = |expanded: &mut dyn FnMut() -> Result<()>| {
            let (done, inks) = noting_inks(expanded);
            if done.is_ok() {
                fill_inks = fill_inks.and(inks);
            }
            done
        };
        undone.gradient_fills(&mut fill_effects, |effects| noting(&mut || expand_gradient_fills(s, to, effects)))?;
        let held = super::intertwine::refused_under(&s.doc()?.doc, &selected_roots(s)?);
        undone.pattern_fills(&mut fill_effects, |effects| noting(&mut || expand_pattern_fills(s, effects)))?;
        brought.extend(super::intertwine::refused_since(&s.doc()?.doc, &selected_roots(s)?, &held));
    }
    let nothing = fill_effects.no_change_reason();
    let restored = restore_left(s, &unexpanded, &left_envelopes, &fill_effects.objects.held)?;
    let mut left_live = stays.left(s)?;
    left_live.append(&mut left_envelopes);
    left_live.append(&mut left_type);
    left_live.append(&mut left_stroked);
    if s.doc()?.revision == rev0 || (restored && s.doc()?.doc.layers == unexpanded.layers) {
        return Err(own_paint::no_change_error(appearance.no_change_error(undone, nothing), &left_live));
    }
    if !ended.is_empty() || !lifted.is_empty() {
        s.edit("Expand", |d, sel| {
            if !lifted.is_empty() {
                super::dimension::put_back(d, lifted);
                // The dimensions put back follow what Expand made of the art they measure: a
                // dimension whose art no longer fits its link stays where it was, no longer linked.
                super::dimension::refresh(&before, d)?;
                keep_boxes(d, boxes);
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
            return Err(own_paint::no_change_error(appearance.no_change_error(undone, nothing), &left_live));
        }
    }
    if let Some(expanded) = expanded_meshes {
        expanded.settle(s)?;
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
    undone.add_warnings(&mut reply);
    fill_effects.add_warnings(&mut reply);
    add_pass_warnings(&mut reply, &passes.warnings);
    // Expand Appearance can have given the same warning.
    let said = reply["warning"].as_str().unwrap_or_default().to_string();
    for note in stroke_inks.and(fill_inks).warnings().filter(|note| !said.contains(note)) {
        append_warning(&mut reply, note);
    }
    own_paint::report_left(&mut reply, &left_live);
    Ok(reply)
}

/// Add `warnings`, those of the expansion of placed documents, to Expand's `reply`, but for those that an
/// earlier step gave there.
fn add_pass_warnings(reply: &mut Value, warnings: &[String]) {
    for warning in warnings {
        if !reply["warningDetails"].as_array().is_some_and(|given| given.iter().any(|detail| detail == warning)) {
            append_warning(reply, warning);
        }
    }
}

/// Expand the envelopes in the selection, except those in `held`. `e`, what the selection holds, follows, as
/// the paint of the groups around them can become paths; `left` gets those that stay for that paint. Returns
/// `false` when the step stops for the reason that `appearance`, the step before it, gives: that error names
/// the first step that stopped.
fn expand_selected_envelopes(
    s: &mut Session,
    appearance: &AppearanceExpansion,
    held: &HashSet<NodeId>,
    e: &mut Expandable,
    left: &mut Vec<NodeId>,
) -> Result<bool> {
    let roots = selected_roots(s)?;
    let envs = super::live::envelopes_under(&s.doc()?.doc, &roots, held);
    if envs.is_empty() {
        return Ok(true);
    }
    let mut stay = vec![];
    // test-lint: allow kept-box `expand_envelopes` keeps the boxes
    let result = s.edit("Expand", |d, _| {
        let before = d.clone();
        super::live::expand_envelopes(d, envs, &mut stay)?;
        fit_expanded_wraps(&before, d, &roots)
    });
    if let (AppearanceExpansion::Skipped { warning, .. }, Err(EngineError::Other(message))) = (appearance, &result)
        && ((*warning == STROKES_LEFT && message == super::live::ENVELOPE_STROKE_TOO_COMPLEX)
            || (*warning == EFFECTS_LEFT && message == super::live::ENVELOPE_EFFECT_INCOMPLETE))
    {
        return Ok(false);
    }
    // When all of them stay, the edit is undone.
    if !matches!(&result, Err(EngineError::Other(message)) if message == LEFT_AS_THEY_ARE) {
        result?;
        *e = Expandable::of(&s.doc()?.doc, &roots);
    }
    left.append(&mut stay);
    Ok(true)
}

/// Is there a contour gradient under `roots` that Fill has to expand? Those in `envelopes`, which stay with their
/// contents, and in paths that keep their fills are left out.
fn expands_contour_fill(d: &Document, roots: &[NodeId], envelopes: &[NodeId], effects: &mut FillEffects) -> bool {
    let kept: HashSet<NodeId> = envelopes.iter().filter_map(|id| d.node(*id)).flat_map(|n| ids_in(n, |_| true)).collect();
    let holds = |i: &AppearanceItem| matches!(gradient_fill(i), Some((_, g)) if g.contour().is_some());
    let mut contour = false;
    for root in roots.iter().filter_map(|id| d.node(*id)) {
        root.walk(&mut |n| {
            contour = contour
                || (d.leaf_with_open_fills_hidden(n).appearance.items.iter().any(holds) && !kept.contains(&n.id) && !effects.stays(d, n, true));
        });
    }
    contour
}

/// Give the envelopes `left`, which stay envelopes, and the objects in `held`, which Expand Appearance left, the
/// contents that they have in `before`, the document as it was before the first step. Returns whether any changed.
/// The steps before make plain art of the live objects in them. An object keeps the new contents when a step made
/// art of itself, of its effects or of those of a group around it, or when it is the copy of one that a live
/// object around it held.
fn restore_left(s: &mut Session, before: &Document, left: &[NodeId], held: &HashSet<NodeId>) -> Result<bool> {
    let d = &s.doc()?.doc;
    // What a held object holds is held too, and goes back with it.
    let outermost = |id: &&NodeId| d.ancestry(**id).is_some_and(|up| !up.iter().any(|a| a != *id && held.contains(a)));
    let in_place = |id: NodeId| {
        let around = d.ancestry(id)?;
        let same = |up: &NodeId| match (before.node(*up), d.node(*up)) {
            (Some(was), Some(now)) => {
                let plain = matches!(was.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
                (plain || *up == id) && was.appearance.effects == now.appearance.effects
            }
            _ => false,
        };
        (before.ancestry(id)? == around && around.iter().all(same)).then_some(())?;
        let (was, now) = (before.node(id)?, d.node(id)?);
        let same_kind = std::mem::discriminant(&was.kind) == std::mem::discriminant(&now.kind);
        (same_kind && was.appearance == now.appearance && was != now).then(|| was.clone())
    };
    let changed: Vec<Node> = left.iter().chain(held.iter().filter(outermost)).filter_map(|id| in_place(*id)).collect();
    if changed.is_empty() {
        return Ok(false);
    }
    s.edit("Expand", |d, _| {
        for was in changed {
            if let Some(n) = d.node_mut(was.id) {
                *n = was;
            }
        }
        Ok(true)
    })
}

/// Make the live shapes, flares and generated art in the selection plain art, except those in `envelopes`,
/// which stay with their contents, and those in `held`.
fn drop_selected_live(s: &mut Session, envelopes: &[NodeId], held: &HashSet<NodeId>) -> Result<()> {
    let roots = selected_roots(s)?;
    let stays: HashSet<NodeId> = envelopes.iter().chain(held).copied().collect();
    let dropped = s.edit("Expand", |d, _| {
        let mut changed = false;
        for r in &roots {
            if let Some(n) = d.node_mut(*r) {
                changed |= drop_live_except(n, &stays);
            }
        }
        if changed { Ok(()) } else { Err(EngineError::Other(LEFT_AS_THEY_ARE.into())) }
    });
    match dropped {
        Err(EngineError::Other(message)) if message == LEFT_AS_THEY_ARE => Ok(()),
        dropped => dropped,
    }
}

/// Outline the type in the selection, as Create Outlines does, except that in `envelopes`, which stay with
/// their contents, and the type that `effects` keeps. `e` follows, as the paint of the groups around the type can
/// become paths with strokes; `left` gets the type that stays for that paint. `undone` notes why the step was
/// undone.
fn outline_selected_type(
    s: &mut Session,
    e: &mut Expandable,
    effects: &mut FillEffects,
    envelopes: &[NodeId],
    left: &mut Vec<NodeId>,
    undone: &mut Undone,
) -> Result<()> {
    let d = &s.doc()?.doc;
    let kept: HashSet<NodeId> = envelopes.iter().filter_map(|id| d.node(*id)).flat_map(|n| ids_in(n, |_| true)).collect();
    let mut stays = |d: &Document, n: &Node| kept.contains(&n.id) || effects.keep_type(d, n);
    match super::typecmd::outline_type_except(s, &json!({}), &mut stays, left) {
        Err(error) => undone.note_type(error)?,
        Ok(_) if !e.stroke => e.stroke = Expandable::of(&s.doc()?.doc, &selected_roots(s)?).stroke,
        _ => {}
    }
    Ok(())
}

/// The error of the step for gradient fills when it finds none to expand.
const NO_GRADIENT_FILLS: &str = "Expand: no gradient fills";

/// The warning for paths that kept their gradient and pattern fills because a geometry effect could
/// not be applied in full.
const FILLS_LEFT: &str = "Expand left some gradient and pattern fills as they were because a geometry effect could not be applied in full";
/// Expand's error when nothing else changes and such a path kept its fills. Public for integration tests.
#[doc(hidden)]
pub const FILLS_INCOMPLETE: &str = "Expand: a geometry effect could not be applied in full";

/// The warning for pattern fills that stay because their tiles are over a limit ([`PatternsKept::over_limit`]).
pub const TILES_LEFT: &str = "Expand left some pattern fills as they were because their tiles are too many, too detailed or too far away";
/// Expand's error when nothing else changes and such a fill stays.
pub const TILES_OVER_LIMIT: &str = "Expand: the tiles of the pattern fill are too many, too detailed or too far away";
/// The warning for pattern fills that stay because of the art in their tiles ([`PatternsKept::unplaced_art`]).
pub const TILE_ART_LEFT: &str = "Expand left some pattern fills as they were because some art in their tiles can't be expanded";
/// Expand's error when nothing else changes and such a fill stays.
pub const TILE_ART_UNPLACED: &str = "Expand: some art in the tiles of the pattern fill can't be expanded";

/// Is `n` a live shape, a flare or generated art, which [`drop_selected_live`] makes plain?
fn is_live_shape(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { live: Some(_), .. }) || n.extras().flare.is_some() || n.extras().generated.is_some()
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
    /// lists the sampled symbol copies that stay linked, and gets the new ids of their copies. The effects
    /// take from `objects`, which gets the objects that stay as they are because they made too many. `undone`
    /// notes why the step was undone when the document that it made was refused.
    fn run(s: &mut Session, linked: &mut Vec<NodeId>, objects: &mut EffectObjects, undone: &mut Undone) -> Result<Self> {
        let (objects_left, whole) = (objects.left, objects.whole.clone());
        match super::effectcmd::expand_appearance_except(s, &json!({}), linked, true, objects) {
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
            Err(error) if matches!(&error, EngineError::Other(message) if message == FACES_LEFT) => Ok(Self::Skipped { error, warning: FACES_LEFT }),
            Err(error) if matches!(&error, EngineError::Other(message) if message == SHAPES_LEFT) => {
                Ok(Self::Skipped { error, warning: SHAPES_LEFT })
            }
            // Expand still refuses to leave a process color on a grayscale image with transparency.
            Err(e) if super::paint::is_colorize_refusal(&e) => Err(e),
            Err(e) => {
                // What the undone step made, and what it left to stay within the limit, does not count.
                // The objects it left for the effects around them are still in them, so the next steps leave them.
                (objects.left, objects.whole) = (objects_left, whole);
                undone.note_appearance(e).map(|()| Self::NoWarning)
            }
        }
    }

    /// Expand's error when no step changed anything: the one of this step, or that of the first of the steps
    /// that were `undone`, or else `reason`.
    fn no_change_error(self, undone: Undone, reason: &str) -> EngineError {
        if let Self::Skipped { error, .. } = self {
            return error;
        }
        undone.into_error().unwrap_or_else(|| EngineError::Other(reason.into()))
    }

    /// Put the step's warnings before the warnings already in Expand's reply. A warning that the reply has
    /// is given once.
    fn add_warning(self, result: &mut Value) {
        let (mut warning, mut details) = match self {
            Self::Warning { warning, details } => (warning, details),
            Self::Skipped { warning, .. } => (json!(warning), vec![json!(warning)]),
            Self::NoWarning => return,
        };
        if let Some(later) = result.get("warningDetails").and_then(Value::as_array)
            && details.iter().any(|detail| later.contains(detail))
        {
            details.retain(|detail| !later.contains(detail));
            if details.is_empty() {
                return;
            }
            warning = json!(details.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "));
        }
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

/// The geometry effects that Expand applies while it outlines strokes and expands gradient and pattern
/// fills.
struct FillEffects {
    /// The objects that they may still make, and the ones that keep their fills and strokes because effects
    /// made too many: those that Expand Appearance left as they are, and the paths whose stroke effects do.
    objects: EffectObjects,
    /// Whether a path kept its fills or strokes because its effects could not be applied in full.
    left: bool,
    /// The paths and type that stay as they are to keep the faces of a 3D effect around them.
    faces: KeptFaces,
    /// The Pathfinder and Vector Bevel effects for which paths keep their fills and strokes.
    shapes: KeptShapes,
    /// Why pattern fills stay whose paths have no such effects.
    patterns: PatternsKept,
}

impl FillEffects {
    fn new() -> Self {
        Self {
            objects: EffectObjects::new(),
            left: false,
            faces: KeptFaces::default(),
            shapes: KeptShapes::default(),
            patterns: PatternsKept::default(),
        }
    }

    /// Does path `l` keep its fills because Expand Appearance left it for an effect around it, because it is in a
    /// compound shape ([`only_shapes`]), because the art of its fill would change the faces of a 3D effect
    /// ([`KeptFaces::keeps_fills`]), or because a Pathfinder or Vector Bevel effect takes its shapes
    /// ([`KeptShapes::keep_if`])? `own_fill` tells whether it has a fill to expand. The fills that its effects paint
    /// expand too ([`painted_fills`]).
    fn stays(&mut self, d: &Document, l: &Node, own_fill: bool) -> bool {
        let painted = own_fill || vectorcraft_render::effects::has_painted_effects(l);
        let expands = || own_fill || painted_fills(d, &d.leaf_with_open_fills_hidden(l)).fill;
        self.objects.held.contains(&l.id)
            || (painted && only_shapes(d, l))
            || (own_fill && self.faces.keeps_fills(d, l, l.id))
            || (painted && self.shapes.keep_if(d, l, expands))
    }

    /// Does type `n` stay type? It does in an object that Expand Appearance left for an effect around it, and
    /// where its outlines would change the faces of a 3D effect ([`KeptFaces::keeps_type`]).
    fn keep_type(&mut self, d: &Document, n: &Node) -> bool {
        self.objects.held.contains(&n.id) || self.faces.keeps_type(d, n, n.id)
    }

    /// Does any art stay as it is to keep the faces of a 3D effect?
    fn keeps_faces(&self) -> bool {
        !self.faces.is_empty() || self.objects.held.iter().any(|id| !self.objects.shaped.contains(id))
    }

    /// Does any art stay as it is for a Pathfinder or Vector Bevel effect?
    fn keeps_shapes(&self) -> bool {
        !self.shapes.is_empty() || !self.objects.shaped.is_empty()
    }

    /// Expand's error when no step changed anything.
    fn no_change_reason(&self) -> &'static str {
        match self {
            Self { left: true, .. } => FILLS_INCOMPLETE,
            _ if self.keeps_faces() => FACES_LEFT,
            _ if self.keeps_shapes() => SHAPES_LEFT,
            Self { patterns: PatternsKept { over_limit: true, .. }, .. } => TILES_OVER_LIMIT,
            Self { patterns: PatternsKept { unplaced_art: true, .. }, .. } => TILE_ART_UNPLACED,
            _ => NOTHING_TO_EXPAND,
        }
    }

    /// Add the warnings for the art that stays to Expand's `result`: [`FILLS_LEFT`], [`FACES_LEFT`] and
    /// [`SHAPES_LEFT`] unless Expand Appearance gave the same reason there, [`TILES_LEFT`] and [`TILE_ART_LEFT`].
    fn add_warnings(&self, result: &mut Value) {
        let reasons = [
            (self.left, EFFECTS_LEFT, FILLS_LEFT),
            (self.keeps_faces(), FACES_LEFT, FACES_LEFT),
            (self.keeps_shapes(), SHAPES_LEFT, SHAPES_LEFT),
            (self.patterns.over_limit, TILES_LEFT, TILES_LEFT),
            (self.patterns.unplaced_art, TILE_ART_LEFT, TILE_ART_LEFT),
        ];
        for (applies, given, warning) in reasons {
            if applies && !result["warning"].as_str().is_some_and(|warning| warning.contains(given)) {
                append_warning(result, warning);
            }
        }
    }

    /// [`effect_objects`] of path `l`, whose fills or strokes that `picked` picks expand: none when it has
    /// none of its own (`own`). `None` for a path that stays whole.
    fn objects_of(&self, d: &Document, l: &Node, own: bool, picked: impl Fn(&AppearanceItem) -> bool) -> Option<usize> {
        if self.objects.whole.contains(&l.id) {
            return None;
        }
        Some(if own { effect_objects(d, l, picked) } else { 0 })
    }

    /// Does path `l` keep its strokes, as it stays whole or outlining them would make more objects than may
    /// still be made? Takes the objects of the strokes that are outlined.
    fn keep_strokes(&mut self, d: &Document, l: &Node) -> bool {
        let stroke = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(st) if outlinable(st));
        if !l.appearance.items.iter().any(stroke) {
            return false;
        }
        if self.objects.held.contains(&l.id) || self.faces.keeps_strokes(d, l, l.id) || self.shapes.keep(d, l) {
            return true;
        }
        let left = self.objects_of(d, l, true, stroke).and_then(|objects| self.objects.left.checked_sub(objects));
        self.objects.left = left.unwrap_or(self.objects.left);
        if left.is_none() {
            self.objects.whole.insert(l.id);
            self.left = true;
        }
        left.is_none()
    }
}

/// How many objects the geometry effects of path `l` make, with those of its fills and strokes that `picked`
/// picks: the subpaths that the outlines gain, as each copy is one.
fn effect_objects(d: &Document, l: &Node, picked: impl Fn(&AppearanceItem) -> bool) -> usize {
    use vectorcraft_render::effects::has_geometry;
    let reshaped = reshaped(d, l);
    let drawn = reshaped.as_ref().unwrap_or(l);
    let (Some((own, _)), Some((path, _))) = (node_path(l), node_path(drawn)) else { return 0 };
    let Some(bounds) = path.bounds() else { return 0 };
    let subpaths = path.subpaths.len();
    let items = drawn.appearance.items.iter().filter(|i| has_geometry(i.effects()) && picked(i));
    let gained = items.filter_map(|i| fill_shape(d, drawn, i, &path, bounds)).map(|(_, filled, ..)| filled.subpaths.len().saturating_sub(subpaths));
    gained.fold(subpaths.saturating_sub(own.subpaths.len()), usize::saturating_add)
}

/// What `expand` makes of a path, or `None`, which keeps the path with its effects, when a geometry
/// effect or the outline of a stroke one makes could not be made in full, or when the `objects` that its
/// effects make ([`FillEffects::objects_of`]) are more than may still be made or `None`. `effects.left` is
/// then set if the path has a fill to expand, of its own (`own_fill`) or in what its effects made, for
/// which `expand` sets the cell it gets.
fn with_whole_effects(
    effects: &mut FillEffects,
    objects: Option<usize>,
    own_fill: bool,
    expand: impl FnOnce(&Cell<bool>) -> Option<Node>,
) -> Option<Node> {
    use vectorcraft_render::effects::{try_live_outlines, try_whole_effects};
    let Some(objects_left) = objects.and_then(|objects| effects.objects.left.checked_sub(objects)) else {
        effects.left |= own_fill;
        return None;
    };
    let has_fill = Cell::new(own_fill);
    let made = try_live_outlines(|| try_whole_effects(|| expand(&has_fill)));
    let Ok(Ok(made)) = made else {
        effects.left |= has_fill.get();
        return None;
    };
    if made.is_some() {
        effects.objects.left = objects_left;
    }
    made
}

/// Replace every gradient fill of the selected paths by art (see [`expand_fills`]). A path whose
/// geometry effects could not be applied in full stays as it is, and `effects.left` is set. So does one
/// in a compound shape ([`only_shapes`]).
fn expand_gradient_fills(s: &mut Session, to: GradientTo, effects: &mut FillEffects) -> Result<()> {
    let roots = selected_roots(s)?;
    let mut expand = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| -> Result<()> {
        let before = d.clone();
        let (mut ids, mut changed) = (vec![], 0);
        for r in &roots {
            let (id, n) = replace_leaves(d, *r, |d, l| {
                let _copies = vectorcraft_render::effects::JoinedCopies::under_ancestors_of(d, l.id);
                let drawn = d.leaf_with_open_fills_hidden(l);
                let own_fill = drawn.appearance.items.iter().any(|i| gradient_fill(i).is_some());
                if effects.stays(d, l, own_fill) {
                    return Ok(None);
                }
                let objects = effects.objects_of(d, &drawn, own_fill, |i| gradient_fill(i).is_some());
                let (art, inks) = noting_inks(|| {
                    with_whole_effects(effects, objects, own_fill, |found| {
                        expand_fills(d, &drawn, to, found).map(|art| with_open_parts(d, l, &drawn, art))
                    })
                });
                // A path that keeps its fills keeps their inks.
                if art.is_some() {
                    note_inks(inks);
                }
                Ok(art)
            })?;
            ids.push(id);
            changed += n;
        }
        if changed == 0 {
            return Err(EngineError::Other(NO_GRADIENT_FILLS.into()));
        }
        fit_made_wraps(&before, d, ids.iter().copied())?;
        sel.set(ids);
        Ok(())
    };
    // Geometry effects shape the art, and an envelope maps from a box without them.
    s.edit("Expand", |d, sel| d.keep_envelope_sources(&roots, |d| expand(d, sel)))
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
    let mut baked = vectorcraft_render::effects::try_whole_effects(|| vectorcraft_render::effects::bake_type_appearance(Some(&*d), &own)).ok()??;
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
/// gradient fill can be expanded. A path drawn through art of separate objects, such as copies that each
/// paint the gradient, is expanded object by object ([`expand_drawn`]). If the expanded pieces together
/// pass the generated object limit, the path keeps its fills and Expand warns. Sets `found` when the
/// path or an object of that art has a gradient fill.
fn expand_fills(d: &mut Document, l: &Node, to: GradientTo, found: &Cell<bool>) -> Option<Node> {
    let picked = |_: &Document, i: &AppearanceItem| gradient_fill(i).is_some();
    expand_drawn(d, l, usize::MAX, &picked, &mut |d, piece, _| {
        found.set(found.get() || piece.appearance.items.iter().any(|i| gradient_fill(i).is_some()));
        expand_piece_fills(d, piece, to)
    })
}

/// [`expand_fills`] of a path that is not drawn through art of separate objects.
fn expand_piece_fills(d: &mut Document, l: &Node, to: GradientTo) -> Option<Node> {
    if !matches!(l.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || !l.appearance.items.iter().any(|i| gradient_fill(i).is_some()) {
        return None;
    }
    if let Some(image) = PlacedImage::of(l) {
        let placed = expanded_image(d, &image, usize::MAX, |d, art, _| expand_piece_fills(d, art, to))?;
        return Some(stand_in(d, l, placed));
    }
    let images = item_images(l, |i| gradient_fill(i).is_some());
    let reshaped = reshaped(d, l);
    let placing = reshaped.as_ref().and_then(|_| placing_images(d, l));
    let l = reshaped.as_ref().unwrap_or(l);
    let (path, _) = node_path(l)?;
    let bounds = path.bounds()?;
    let mut parts = vec![];
    let mut rest = vec![];
    let mut expanded = false;
    for (at, item) in l.appearance.items.iter().enumerate() {
        // Items that paint nothing go; a gradient that can't be expanded stays.
        let art = if let Some(image) = image_at(&images, at) {
            expanded_image(d, image, usize::MAX, |d, art, _| expand_piece_fills(d, art, to))
        } else {
            gradient_fill(item).and_then(|_| {
                let (fl, path, bounds, moved) = fill_shape(d, l, item, &path, bounds)?;
                let (f, g) = gradient_fill(&moved)?;
                gradient_art(d, &fl, &path, bounds, f, g, to)
            })
        };
        let Some(art) = art else {
            if item.visible() && !item.paint().is_none() {
                rest.push(at);
            }
            continue;
        };
        if !rest.is_empty() {
            parts.push(unexpanded_copy(d, l, placing.as_ref(), &std::mem::take(&mut rest)));
        }
        parts.push(art);
        expanded = true;
    }
    if !expanded {
        return None;
    }
    if !rest.is_empty() {
        parts.push(unexpanded_copy(d, l, placing.as_ref(), &rest));
    }
    assemble(d, l, parts)
}

/// Gradient fill `f` (gradient `g`) of path `l` (outline `path`, box `bounds`) as art, with the
/// fill's opacity, blend mode and effects other than geometry effects ([`fill_effects`]).
fn gradient_art(d: &mut Document, l: &Node, path: &PathData, bounds: Rect, f: &FillLayer, g: &GradientPaint, to: GradientTo) -> Option<Node> {
    let (content, inks) = noting_inks(|| {
        if g.gradient.kind == GradientKind::Freeform {
            let m = GradientMesh::for_path_with(path, FREEFORM_MESH, FREEFORM_MESH, &*gradient_sampler(g, bounds, d))?;
            note_unlinked(d, &g.gradient);
            Some(vec![Node::new(d.alloc_id(), NodeKind::Mesh(m))])
        } else {
            gradient_content(d, g, bounds, f.overprint, to)
        }
    });
    let content = content?;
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
    note_inks(inks);
    Some(art)
}

/// The art of gradient `g` over box `bounds`: a mesh or solid shapes that overprint when `overprint`,
/// linked to the swatches of its stops. Two spot inks that mix are in parts of their own, multiplied
/// over each other ([`ink_layers_in`]). `None` when it needs more runs than are written ([`padded_on`]).
fn gradient_content(d: &mut Document, g: &GradientPaint, bounds: Rect, overprint: bool, to: GradientTo) -> Option<Vec<Node>> {
    let all = &g.gradient;
    // `None` as well for a mesh whose points would print process inks with a spot ink.
    let art_of = |d: &mut Document, gradient: &Gradient, in_layers: bool, overprint: bool| -> Option<Vec<Node>> {
        // A gradient that repeats or reflects expands as its stops repeated over the box (and
        // stays a gradient when the box needs more runs than are written).
        let g = GradientPaint { gradient: gradient.clone(), ..g.clone() };
        let (g, runs) = padded_on(d, &g, bounds)?;
        let frame = Frame::new(&g, bounds);
        // The layers are mixes of inks already.
        let mixed = if in_layers { Cow::Borrowed(&g.gradient) } else { as_drawn(&g.gradient, d) };
        match to {
            GradientTo::Mesh => {
                let mesh = frame.mesh(&mixed)?;
                Some(vec![Node::new(d.alloc_id(), NodeKind::Mesh(mesh))])
            }
            GradientTo::Objects(n) => {
                // Where the inks change, steps that overprint lie side by side: the ink of one would print through the next.
                let apart = (in_layers && overprint).then(|| super::colormgmt::doc_cms(d));
                let steps = frame.pieces(&mixed, n as usize, runs, apart.as_deref()).into_iter();
                let step = |(shape, stop): (PathData, GradientStop)| {
                    let unprinted = if in_layers && overprint { unprinted_paint(d, all, &stop) } else { None };
                    let fill = FillLayer { opacity: stop.opacity, overprint, ..FillLayer::new(unprinted.unwrap_or_else(|| flat_paint(d, &stop))) };
                    Node::path(d.alloc_id(), shape, Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() })
                };
                Some(steps.map(step).collect())
            }
        }
    };
    let one_part = |d: &mut Document, mut art: Vec<Node>| -> Option<Node> {
        if art.len() == 1 { art.pop() } else { Some(Node::group(d.alloc_id(), art.into_iter().map(Arc::new).collect())) }
    };
    let kinds = if to == GradientTo::Mesh { [InkParts::Mesh, InkParts::Apart].as_slice() } else { &[InkParts::Steps] };
    let printed = painted_links(d, g, bounds);
    // The stops of a gradient that repeats or reflects lie elsewhere on the box.
    let painted = if all.is_spread() { Painted::EVERYWHERE } else { Frame::new(g, bounds).painted() };
    for parts in kinds {
        let Some(InkLayers { layers, opacity, shifted }) = ink_layers_in(d, all, *parts, painted) else { break };
        let Some(mut arts) = layers.iter().map(|layer| art_of(d, layer, true, overprint)).collect::<Option<Vec<_>>>() else { continue };
        let ((), inks) = noting_inks(|| finish_gradient_links(d, &printed, &mut arts));
        let inks = inks.and(InkNotes { lost: false, shifted });
        if arts.len() == 1 && opacity.is_none() {
            note_inks(inks);
            return arts.pop();
        }
        let parts = arts.into_iter().map(|art| one_part(d, art)).collect::<Option<Vec<_>>>()?;
        let opacity = match opacity {
            Some(grays) => {
                let art = art_of(d, &grays, true, false)?;
                Some(one_part(d, art)?)
            }
            None => None,
        };
        let art = stacked(d, &layers, parts, opacity)?;
        note_inks(inks);
        return Some(vec![art]);
    }
    // Without links to swatches, any two stops mix as one stop, so the runs of a gradient that
    // repeats keep the curve of Smooth midpoints between two swatches.
    let art = art_of(d, &g.gradient.without_links(), false, overprint)?;
    note_missing_links(printed, []);
    Some(art)
}

/// The inks that gradient `g` prints over box `bounds` ([`printed_links`]): not those of stops outside it.
fn painted_links(d: &Document, g: &GradientPaint, bounds: Rect) -> HashSet<String> {
    let mut links = printed_links(d, &g.gradient, Painted::EVERYWHERE);
    if links.is_empty() {
        return links;
    }
    let Some((on_box, _)) = padded_on(d, g, bounds) else { return links };
    let [painted, anywhere] = [Frame::new(&on_box, bounds).painted(), Painted::EVERYWHERE].map(|painted| printed_links(d, &on_box.gradient, painted));
    // An ink that the repeated stops leave out is one that the art loses.
    links.retain(|name| painted.contains(name) || !anywhere.contains(name));
    links
}

/// Notes the inks of `printed` missing from the generated art before settling its mesh links.
fn finish_gradient_links(d: &Document, printed: &HashSet<String>, arts: &mut [Vec<Node>]) {
    let art = arts.iter().flatten();
    let mesh_links = art
        .clone()
        .flat_map(|n| match &n.kind {
            NodeKind::Mesh(mesh) => mesh.points.as_slice(),
            _ => &[],
        })
        .filter(|p| ink_amount(p.tint) > 0.0)
        .filter_map(|p| p.swatch.as_deref());
    let step_links = art.filter_map(|n| n.appearance.fill()).flat_map(|f| step_ink_links(&f.paint));
    note_missing_links(printed.clone(), mesh_links.chain(step_links));
    for n in arts.iter_mut().flatten() {
        if let NodeKind::Mesh(mesh) = &mut n.kind {
            settle_links(d, mesh);
        }
    }
}

/// Printing links in the actual paint of a step.
fn step_ink_links(paint: &Paint) -> impl Iterator<Item = &str> {
    let solid = match paint {
        Paint::Solid { swatch, tint, .. } if ink_amount(*tint) > 0.0 => swatch.as_deref(),
        _ => None,
    };
    let stops = match paint {
        Paint::Gradient(g) => g.gradient.stops.as_slice(),
        _ => &[],
    };
    solid.into_iter().chain(stops.iter().filter(|s| ink_amount(s.tint) > 0.0).filter_map(|s| s.swatch.as_deref()))
}

/// Replace every pattern fill of the selected paths by the tiles it paints (see [`expand_patterns`]).
/// A path whose geometry effects could not be applied in full stays as it is, and `effects.left` is set.
/// So does one in a compound shape ([`only_shapes`]). `effects.patterns` gets why other pattern fills stay.
fn expand_pattern_fills(s: &mut Session, effects: &mut FillEffects) -> Result<()> {
    let roots = selected_roots(s)?;
    let mut expand = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| -> Result<()> {
        let before = d.clone();
        let (mut ids, mut changed) = (vec![], 0);
        for r in &roots {
            let (id, n) = replace_leaves(d, *r, |d, l| {
                let _copies = vectorcraft_render::effects::JoinedCopies::under_ancestors_of(d, l.id);
                let drawn = d.leaf_with_open_fills_hidden(l);
                let own_fill = drawn.appearance.items.iter().any(|i| pattern_fill(d, i).is_some());
                if effects.stays(d, l, own_fill) {
                    return Ok(None);
                }
                let objects = effects.objects_of(d, &drawn, own_fill, |i| pattern_fill(d, i).is_some());
                let definitions = Definitions::of(d);
                let left = std::mem::take(&mut effects.left);
                let mut kept = PatternsKept::default();
                let (art, inks) = noting_inks(|| {
                    with_whole_effects(effects, objects, own_fill, |found| {
                        expand_patterns(d, &drawn, &mut kept, found).map(|art| with_open_parts(d, l, &drawn, art))
                    })
                });
                if !effects.left {
                    effects.patterns = effects.patterns.union(kept);
                }
                effects.left |= left;
                if art.is_some() {
                    note_inks(inks);
                } else {
                    definitions.restore(d);
                }
                Ok(art)
            })?;
            ids.push(id);
            changed += n;
        }
        if changed == 0 {
            return Err(EngineError::Other(NOTHING_TO_EXPAND.into()));
        }
        fit_made_wraps(&before, d, ids.iter().copied())?;
        sel.set(ids);
        Ok(())
    };
    s.edit("Expand", |d, sel| d.keep_envelope_sources(&roots, |d| expand(d, sel)))
}

/// Path `l` with each pattern fill turned into the tiles it paints over the box of the outline it
/// fills, in a clip group shaped like that outline with the fill's opacity, blend mode and effects
/// other than geometry effects, in appearance order: the other items stay on plain copies of the
/// path. The path's geometry effects ([`reshaped`]) and each fill's own ([`fill_shape`]) shape
/// that outline first, as on the canvas. The tiles are drawn as the canvas draws them
/// (`pattern_tiles` in vectorcraft-flatten). A pattern fill that yields no tiles stays. `kept` records
/// tile limits and tile art that can't be placed. `None` when no pattern fill expands. A path drawn
/// through art of separate objects, such as copies, expands object by object ([`expand_drawn`]). If the
/// expanded pieces together pass the generated object limit, the path keeps its fills and Expand warns.
/// Sets `found` when the path or an object of that art has a pattern fill.
fn expand_patterns(d: &mut Document, l: &Node, kept: &mut PatternsKept, found: &Cell<bool>) -> Option<Node> {
    // Called for the pattern fills only.
    let which = |_: &Document, _: &AppearanceItem| {
        found.set(true);
        true
    };
    expand_patterns_where(d, l, which, usize::MAX, kept)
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
/// ([`vectorcraft_color::Gradient::padded_in`]), a conic one with its stops repeated around the
/// turn ([`vectorcraft_color::Gradient::unrolled_in`]); others as they are. With it, for the repeated
/// stops, where along the vector (0 to 1) their first run starts and how many runs lie evenly from
/// there to 1. `None` when the box needs more runs than are written
/// ([`vectorcraft_color::Padded::capped`]): the gradient stays.
fn padded_on<'g>(d: &Document, g: &'g GradientPaint, bounds: Rect) -> Option<(std::borrow::Cow<'g, GradientPaint>, Runs)> {
    use std::borrow::Cow;
    if !g.gradient.is_spread() {
        return Some((Cow::Borrowed(g), None));
    }
    let geom = g.resolve(bounds);
    let colors = &g.gradient;
    // Its colors are taken as `sample_keep_model` mixes them, on the curves of its midpoints too. A CMYK
    // document mixes a gray and a CMYK color in inks ([`as_drawn`]).
    let mixes = if d.color_mode == vectorcraft_doc::ColorMode::Cmyk { RunColors::Inks } else { RunColors::Model };
    let most = vectorcraft_color::gradient::MAX_SPREAD_STOPS;
    match colors.padded_in(&geom, bounds, most, mixes) {
        Some(p) if p.capped => None,
        Some(p) => {
            let runs = Some((p.first, p.runs));
            Some((Cow::Owned(GradientPaint { gradient: p.gradient, geom: Some(p.geom), angle: p.geom.angle_deg(), ..g.clone() }), runs))
        }
        None => {
            let runs = Some((0.0, g.gradient.repeat_count() as usize));
            Some((Cow::Owned(GradientPaint { gradient: colors.unrolled_in(most, mixes).into_owned(), geom: Some(geom), ..g.clone() }), runs))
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

/// Where the color changes along a gradient between parameters `t0` and `t1`: both ends, every
/// stop between them (in its own color, so coincident stops keep a sharp edge) and the stops every
/// off-center midpoint adds ([`vectorcraft_color::MidpointCurve::stops_between`]), each with its
/// parameter, in order, with more between them where they are over `max_gap`
/// apart. The color is linear in display RGB between neighbors, as the canvas draws it.
fn breaks(g: &Gradient, t0: f64, t1: f64, max_gap: f64) -> Vec<(f64, GradientStop)> {
    let at = |t: f64| (t, g.stop_at(t as f32));
    let end = |t, start| (t, boundary_stop(g, t, start));
    let mut v = vec![end(t0, true)];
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
            v.push((o, s.clone()));
        }
        if let Some(n) = g.stops.get(i + 1).filter(|_| classic) {
            v.extend(curve.stops_between(s, n).into_iter().map(|(t, _)| f64::from(t)).filter(|t| *t > t0 && *t < t1).map(at));
        }
    }
    v.push(end(t1, false));
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::with_capacity(v.len());
    for w in v.windows(2) {
        out.push(w[0].clone());
        let (a, b) = (w[0].0, w[1].0);
        let n = ((b - a) / max_gap).ceil() as usize;
        out.extend((1..n).map(|k| at(a + (b - a) * k as f64 / n as f64)));
    }
    out.extend(v.pop());
    out
}

/// Samples an endpoint from the inside of the mesh range at a hard edge.
fn boundary_stop(g: &Gradient, t: f64, start: bool) -> GradientStop {
    let mut stops = g.stops.iter().filter(|s| f64::from(s.offset) == t);
    if let Some(first) = stops.next()
        && let Some(last) = stops.next_back()
    {
        return if start { last.clone() } else { first.clone() };
    }
    g.stop_at(t as f32)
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

    /// The parameters of the gradient that cover the box.
    fn painted(&self) -> Painted {
        match (&self.conic, &self.diamond) {
            (Some(_), _) => Painted::VECTOR,
            // No extent: the whole box is the last stop.
            (_, Some((None, ..))) => Painted::new(1.0, f64::INFINITY),
            // Without the margin past the corners.
            (_, Some((_, _, reach))) => Painted::new(0.0, reach / 1.01),
            _ => Painted::new(self.t0, self.t1),
        }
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
    /// changes, so it paints the gradient exactly. Its points link to the swatches of `g`. `None` when
    /// one would print process inks with a spot ink, which only a gradient's stop holds.
    fn mesh(&self, g: &Gradient) -> Option<GradientMesh> {
        let both = std::cell::Cell::new(false);
        let mesh = self.linked_mesh(g, &|p, s| {
            both.set(both.get() || prints_both(s));
            p.set_paint(&Paint::Solid { color: s.color, swatch: s.swatch.clone(), tint: s.tint });
        });
        if both.get() { None } else { Some(mesh) }
    }

    /// [`Self::mesh`], with `link` called with each point and the stop of `g` there.
    fn linked_mesh(&self, g: &Gradient, link: &dyn Fn(&mut MeshPoint, &GradientStop)) -> GradientMesh {
        let shown = |s: &GradientStop| (s.color, s.opacity);
        // `stop_of` gives the place among `br` of the point at a row and column.
        let linked = |mut mesh: GradientMesh, br: &[(f64, GradientStop)], stop_of: &dyn Fn(usize, usize) -> usize| {
            let across = mesh.cols as usize + 1;
            for (i, p) in mesh.points.iter_mut().enumerate() {
                if let Some((_, s)) = br.get(stop_of(i / across, i % across)) {
                    link(p, s);
                }
            }
            mesh
        };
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
            return linked(GradientMesh::from_grid(&us, &[0.0, 1.0], &at, &|_, c, _| shown(&br[c].1)), &br, &|_, c| c);
        }
        if let Some((frame, b, reach)) = &self.diamond {
            let Some(frame) = frame else {
                // No extent: the whole box is the last stop.
                let last = [(1.0, g.stop_at(1.0))];
                let at = |u: f64, v: f64| Point::new(b.x0 + u * b.width(), b.y0 + v * b.height());
                return linked(GradientMesh::from_grid(&[0.0, 1.0], &[0.0, 1.0], &at, &|_, _, _| shown(&last[0].1)), &last, &|_, _| 0);
            };
            // Rings of squares where the color changes, with columns at the corners: each patch
            // lies between two rings along one side, where the level runs straight across it.
            let br = breaks(g, 0.0, *reach, f64::INFINITY);
            let ts: Vec<f64> = br.iter().map(|(t, _)| t / reach).collect();
            let at = |u: f64, v: f64| *frame * (diamond_perimeter(u).to_vec2() * (v * reach)).to_point();
            const CORNERS: [f64; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
            let mut mesh = linked(GradientMesh::from_grid(&CORNERS, &ts, &at, &|r, _, _| shown(&br[r].1)), &br, &|r, _| r);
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
            let mesh = GradientMesh::from_grid(&angles, &ts, &|u, v| self.at(t(v), u * std::f64::consts::TAU), &|r, _, _| shown(&br[r].1));
            linked(mesh, &br, &|r, _| r)
        } else {
            let mesh =
                GradientMesh::from_grid(&ts, &[0.0, 1.0], &|u, v| self.at(t(u), self.s0 + v * (self.s1 - self.s0)), &|_, c, _| shown(&br[c].1));
            linked(mesh, &br, &|_, c| c)
        }
    }

    /// `n` solid shapes covering the box in paint order, each coloured as the gradient in the
    /// middle of its band: for a linear gradient, rectangles from each band's start to the far
    /// end, for a radial one, nested ellipses (largest first), for a conic one, wedges around the
    /// center from each band's start to the seam, for a diamond one, nested squares (largest
    /// first). Each paints over the ones below except its band, so no seam shows between bands.
    /// A translucent shape is just its band, so nothing doubles up. With `apart`, a shape overlaps neighbors
    /// that print the same inks ([`print_same_inks`]) by up to [`LAP`] and an eighth of the ramp. Conic overlap
    /// uses [`CONIC_LAP`]. Stops repeated in `runs` ([`padded_on`]) get the same whole number of bands in each
    /// run ([`band_edges`]).
    fn pieces(&self, g: &Gradient, n: usize, runs: Option<(f64, usize)>, apart: Option<&Cms>) -> Vec<(PathData, GradientStop)> {
        let opaque = g.stops.iter().all(|s| s.opacity >= 1.0);
        let colors = |e: &[f64]| -> Vec<GradientStop> {
            e.windows(2).map(|w| g.stop_at(((w.first().copied().unwrap_or(0.0) + w.last().copied().unwrap_or(1.0)) / 2.0) as f32)).collect()
        };
        // A plate keeps the darker of two overprinting tints, so there a shape goes on for a short way only.
        let lap = |scale: f64, lo: f64, hi: f64| {
            if apart.is_none() {
                return f64::INFINITY;
            }
            let from = g.stops.first().map_or(lo, |s| lo.max(f64::from(s.offset)));
            let to = g.stops.last().map_or(hi, |s| hi.min(f64::from(s.offset)));
            let run = runs.map_or(f64::INFINITY, |(first, count)| (1.0 - first) / count as f64);
            let span = if to > from { (to - from).min(run) } else { f64::INFINITY };
            (LAP / scale.max(1e-9)).min(span / 8.0)
        };
        // For each band, the first and the last one that it shares its shape with.
        let shared = |stops: &[GradientStop]| -> Vec<(usize, usize)> {
            let joined = |w: &[GradientStop]| opaque && apart.is_none_or(|cms| matches!(w, [a, b] if print_same_inks(cms, a, b)));
            // Whether each band is joined to the next one.
            let mut joins: Vec<bool> = stops.windows(2).map(joined).collect();
            joins.push(false);
            let (mut first, mut last, mut before) = (0, 0, false);
            let mut runs = Vec::with_capacity(stops.len());
            for (k, joined) in joins.iter().enumerate().take(stops.len()) {
                first = if before { first } else { k };
                before = *joined;
                runs.push((first, k));
            }
            for ((k, joined), run) in joins.iter().enumerate().zip(&mut runs).rev() {
                last = if *joined { last } else { k };
                run.1 = last;
            }
            runs
        };
        if let Some((geom, b, _)) = &self.conic {
            // Evenly spaced around the turn, as the wedges are.
            let n = band_edges(0.0, 1.0, n, runs).len().saturating_sub(1);
            let stops: Vec<GradientStop> = geom.conic_wedges(*b, n, false).into_iter().map(|(_, t)| g.stop_at(t as f32)).collect();
            let runs = shared(&stops);
            return geom
                .conic_wedges_until(*b, n, |k, n| {
                    let end = runs.get(k).map_or(k, |run| run.1) + 1;
                    let lap = if apart.is_some() { CONIC_LAP * n as f64 } else { f64::INFINITY };
                    ((k + 1) as f64 + lap).min(end as f64)
                })
                .into_iter()
                .zip(stops)
                .map(|((pts, _), stop)| (PathData::single(SubPath::polyline(&pts, true)), stop))
                .collect();
        }
        if let Some((frame, b, reach)) = &self.diamond {
            let Some(frame) = frame else {
                return vec![(shapes::rectangle(*b), g.stop_at(1.0))];
            };
            // Nested squares about the center, largest first, as a radial gradient's ellipses.
            let edges = band_edges(0.0, *reach, n, runs);
            let square = |t: f64| -> SubPath {
                let pts: Vec<Point> = [0.0, 0.25, 0.5, 0.75].iter().map(|&u| *frame * (diamond_perimeter(u).to_vec2() * t).to_point()).collect();
                SubPath::polyline(&pts, true)
            };
            let stops = colors(&edges);
            let runs = shared(&stops);
            let lap = lap(frame.determinant().abs().sqrt(), 0.0, *reach);
            return stops
                .into_iter()
                .zip(runs)
                .enumerate()
                .rev()
                .map(|(k, (stop, (inner, _)))| {
                    let mut shape = PathData::single(square(edges.get(k + 1).copied().unwrap_or(*reach)));
                    let at = |k: usize| edges.get(k).copied().unwrap_or(0.0);
                    let inner = (at(k) - lap).max(at(inner));
                    if inner > 0.0 {
                        let mut hole = square(inner);
                        hole.reverse();
                        shape.subpaths.push(hole);
                    }
                    (shape, stop)
                })
                .collect();
        }
        let edges = band_edges(self.t0, self.t1, n, runs);
        let stops = colors(&edges);
        let runs = shared(&stops);
        let bands = stops.into_iter().zip(runs).enumerate();
        let edge = |k: usize| edges.get(k).copied().unwrap_or(self.t1);
        let lap = lap(self.along.hypot(), self.t0, self.t1);
        if self.radial {
            let ellipse = |t: f64| {
                let c = self.focal + (self.start - self.focal) * t;
                let m = Affine::new([self.along.x * t, self.along.y * t, self.across.x * t, self.across.y * t, c.x, c.y]);
                shapes::ellipse(Rect::new(-1.0, -1.0, 1.0, 1.0)).transformed(m)
            };
            return bands
                .rev()
                .map(|(k, (stop, (inner, _)))| {
                    let mut shape = ellipse(edge(k + 1));
                    let inner = (edge(k) - lap).max(edge(inner));
                    if inner > 0.0 {
                        let mut hole = ellipse(inner).subpaths.remove(0);
                        hole.reverse();
                        shape.subpaths.push(hole);
                    }
                    (shape, stop)
                })
                .collect();
        }
        bands
            .map(|(k, (stop, (_, last)))| {
                let (a, b) = (edge(k), (edge(k + 1) + lap).min(edge(last + 1)));
                let pts = [self.at(a, self.s0), self.at(b, self.s0), self.at(b, self.s1), self.at(a, self.s1)];
                (PathData::single(SubPath::polyline(&pts, true)), stop)
            })
            .collect()
    }
}

/// The maximum overlap in points between steps of an overprinting gradient, to hide the art below
/// at their smoothed edges.
const LAP: f64 = 1.0;
/// The same around a conic gradient, as a part of a turn.
const CONIC_LAP: f64 = 0.004;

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
/// The mesh samples the inside stop at a hard edge on either endpoint of its range.
#[test]
fn mesh_breaks_keep_the_inside_stops_at_coincident_ends() {
    let stop = |offset, color, name: &str| GradientStop { swatch: Some(name.into()), ..GradientStop::new(offset, color) };
    let (start, end) = (stop(0.0, Color::BLACK, "B"), stop(1.0, Color::BLACK, "B"));
    let stops = vec![stop(0.0, Color::WHITE, "A"), start.clone(), end.clone(), stop(1.0, Color::WHITE, "C")];
    let g = Gradient::new(GradientKind::Linear, stops);
    assert_eq!(breaks(&g, 0.0, 1.0, f64::INFINITY), vec![(0.0, start), (1.0, end)]);
}

#[cfg(test)]
#[test]
fn overprinting_steps_limit_the_overlap_on_short_ramps() {
    let d = Document::new(100.0, 100.0);
    let cms = super::colormgmt::doc_cms(&d);
    let stop = |offset, tint| GradientStop { swatch: Some("Ink".into()), tint, ..GradientStop::new(offset, Color::gray(tint)) };
    for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Diamond] {
        for (length, want) in [(1.0, 0.125), (8.0, 1.0)] {
            let g = Gradient::new(kind, vec![stop(0.0, 1.0), stop(1.0, 0.25)]);
            let mut paint = GradientPaint::new(g);
            paint.geom = Some(vectorcraft_color::GradientGeom { start: Point::ORIGIN, end: Point::new(length, 0.0), aspect: 1.0, focal: None });
            let frame = Frame::new(&paint, Rect::new(0.0, 0.0, 2.0 * length, length));
            let steps = frame.pieces(&paint.gradient, 16, None, Some(&cms));
            let shape = &steps[0].0;
            let overlap = if kind == GradientKind::Linear {
                shape.bounds().unwrap().width() - 2.0 * length / 16.0
            } else {
                let hole = PathData::single(shape.subpaths[1].clone());
                let reach = frame.diamond.as_ref().map_or(frame.t1, |(_, _, reach)| *reach);
                reach * 15.0 / 16.0 * length - hole.bounds().unwrap().x1
            };
            assert!((overlap - want).abs() < 1e-6, "{kind:?}, {length} pt: {overlap} pt overlap");
        }
    }
}

#[cfg(test)]
/// Conic steps overlap on the same ink and stop at a hard ink edge or the seam.
#[test]
fn overprinting_wedges_stop_at_a_hard_ink_edge_and_the_seam() {
    let d = Document::new(100.0, 100.0);
    let cms = super::colormgmt::doc_cms(&d);
    let stop = |offset, color, name: &str| GradientStop { swatch: Some(name.into()), ..GradientStop::new(offset, color) };
    let stops = vec![stop(0.0, Color::BLACK, "A"), stop(0.5, Color::BLACK, "A"), stop(0.5, Color::gray(0.5), "B"), stop(1.0, Color::gray(0.5), "B")];
    let paint = GradientPaint::new(Gradient::new(GradientKind::Conic, stops));
    let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
    let frame = Frame::new(&paint, bounds);
    let plain = paint.resolve(bounds).conic_wedges(bounds, 4, false);
    let over = frame.pieces(&paint.gradient, 4, None, Some(&cms));
    for (i, ((path, _), (wedge, _))) in over.iter().zip(&plain).enumerate() {
        let own_band = PathData::single(SubPath::polyline(wedge, true)).to_bezpath();
        assert_eq!(path.to_bezpath().elements() == own_band.elements(), i == 1 || i == 3, "wedge {i}");
    }
    assert_eq!(over.len(), plain.len());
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
    use super::{
        AppearanceExpansion, FACES_LEFT, FILLS_LEFT, FillEffects, NodeId, PatternsKept, SHAPES_LEFT, TILE_ART_LEFT, TILES_LEFT, WRAPS_DROPPED,
        add_pass_warnings, json, warn_dropped,
    };
    use crate::cmd::patterncmds::report_linked_sampled_symbols;

    #[test]
    fn expand_lists_each_warning_with_dropped_wrap_options() {
        let mut reply = json!({});
        report_linked_sampled_symbols(&mut reply, &[NodeId(1)]);
        let linked = reply["warning"].as_str().unwrap().to_owned();
        AppearanceExpansion::Warning { warning: json!(WRAPS_DROPPED), details: vec![json!(WRAPS_DROPPED)] }.add_warning(&mut reply);
        let patterns = PatternsKept { over_limit: true, unplaced_art: true };
        FillEffects { left: true, patterns, ..FillEffects::new() }.add_warnings(&mut reply);
        warn_dropped(&mut reply, true);
        assert_eq!(reply["warning"], json!(format!("{WRAPS_DROPPED}; {linked}; {FILLS_LEFT}; {TILES_LEFT}; {TILE_ART_LEFT}")));
        assert_eq!(reply["warningDetails"], json!([WRAPS_DROPPED, linked, FILLS_LEFT, TILES_LEFT, TILE_ART_LEFT]));
    }

    /// A warning that both Expand Appearance and the expansion of placed documents give is in the reply once.
    #[test]
    fn expand_gives_a_warning_of_two_steps_once() {
        use vectorcraft_flatten::placed::RANDOM_BLEND_REFUSED;

        let step = |details: &[&str]| AppearanceExpansion::Warning {
            warning: json!(details.join("; ")),
            details: details.iter().map(|detail| json!(detail)).collect(),
        };
        let mut reply = json!({"warning": RANDOM_BLEND_REFUSED, "warningDetails": [RANDOM_BLEND_REFUSED]});
        step(&[RANDOM_BLEND_REFUSED]).add_warning(&mut reply);
        assert_eq!(reply, json!({"warning": RANDOM_BLEND_REFUSED, "warningDetails": [RANDOM_BLEND_REFUSED]}));
        step(&[WRAPS_DROPPED, RANDOM_BLEND_REFUSED]).add_warning(&mut reply);
        assert_eq!(reply["warning"], json!(format!("{WRAPS_DROPPED}; {RANDOM_BLEND_REFUSED}")));
        assert_eq!(reply["warningDetails"], json!([WRAPS_DROPPED, RANDOM_BLEND_REFUSED]));

        // As Expand adds them: those of Expand Appearance first, then those of the placed documents.
        let mut reply = json!({});
        step(&[WRAPS_DROPPED, RANDOM_BLEND_REFUSED]).add_warning(&mut reply);
        add_pass_warnings(&mut reply, &[RANDOM_BLEND_REFUSED.to_owned(), TILES_LEFT.to_owned()]);
        assert_eq!(reply["warning"], json!(format!("{WRAPS_DROPPED}; {RANDOM_BLEND_REFUSED}; {TILES_LEFT}")));
        assert_eq!(reply["warningDetails"], json!([WRAPS_DROPPED, RANDOM_BLEND_REFUSED, TILES_LEFT]));
    }

    /// Objects held by Expand Appearance give Expand a 3D faces reason once per reply.
    #[test]
    fn expand_reports_objects_held_for_3d_faces() {
        let mut effects = FillEffects::new();
        effects.objects.held.insert(NodeId(1));
        assert_eq!(effects.no_change_reason(), FACES_LEFT);

        let mut reply = json!({});
        effects.add_warnings(&mut reply);
        effects.add_warnings(&mut reply);
        assert_eq!(reply["warning"], json!(FACES_LEFT));
        assert_eq!(reply["warningDetails"], json!([FACES_LEFT]));
    }

    /// Objects that stay only for a Pathfinder or Vector Bevel effect have a reason of their own, beside that of
    /// the objects held for 3D faces.
    #[test]
    fn expand_reports_objects_held_for_a_pathfinder_or_bevel_effect() {
        let mut effects = FillEffects::new();
        effects.objects.held.insert(NodeId(1));
        effects.objects.shaped.insert(NodeId(1));
        assert_eq!(effects.no_change_reason(), SHAPES_LEFT);

        let mut reply = json!({});
        effects.add_warnings(&mut reply);
        effects.add_warnings(&mut reply);
        assert_eq!(reply["warning"], json!(SHAPES_LEFT));
        assert_eq!(reply["warningDetails"], json!([SHAPES_LEFT]));

        effects.objects.held.insert(NodeId(2));
        let mut reply = json!({});
        effects.add_warnings(&mut reply);
        assert_eq!(reply["warningDetails"], json!([FACES_LEFT, SHAPES_LEFT]));
    }
}
