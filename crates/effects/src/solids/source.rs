//! The art a 3D effect builds its solids from when its object, or a member of its group, shows art
//! it does not hold as paths: a symbol instance its symbol's art placed by the instance, a blend its
//! key objects and steps, an envelope its bent art, a repeat its copies, a gradient mesh the
//! flat-colored pieces Expand cuts it into, an Intertwine its members with the parts raised over
//! others, a placed document the art of its file inside its crop, a clipping group (or a layer with a
//! clipping mask) its art inside the clipping path, a compound shape the area its members make, in
//! its own paint, type its letters with the art of its inline graphics beside them. Each becomes a
//! plain group of that art, keeping its transparency, so the solids build from what the object
//! shows. Images build no solid: they are traced first. An inline graphic that holds one is left out
//! of the solids of its type ([`left_out_graphics`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{FillRule, PathData, Rect, SubPath};
use craft_pathops as po;
use vectorcraft_doc::color::{BlendMode, Paint};
use vectorcraft_doc::intertwine::tier_areas;
use vectorcraft_doc::live::PlacementCharges;
use vectorcraft_doc::pattern::MaskScope;
use vectorcraft_doc::placed_document::{BrushOwners, KnownFiles};
use vectorcraft_doc::swatches::{node_paints, override_paints};
use vectorcraft_doc::{
    Appearance, AppearanceItem, Document, FillLayer, InlineBounds, InlineMeasured, MAX_INLINE_DEPTH, Node, NodeId, NodeKind, PlacedDocument, Symbol,
    SymbolBoxes, TextObject, fewest_solid_members,
};
use vectorcraft_three_d::{spend_boolean_work, spend_face_work, spend_geometry_work};

use super::{
    Adrift, MAX_MEMBERS, Room, Scope, bent_type, builds_revolve, built_label, carried, is_container, members_apart, mesh_paint, profile, region,
    solid_paints,
};
use crate::geometry::ANCHOR_WORK;
use crate::live::makes_solid;
use crate::reshape::inline_run_pieces;
use crate::{GeomContext, is_geometry, is_pathfinder, is_three_d};

/// The deepest nesting of objects that [`resolves`] takes resolved for one 3D effect.
const MAX_DEPTH: usize = 64;

/// The most objects resolving one 3D effect's art may visit or make: every object listed (hidden
/// ones and guides included), every object resolved ([`resolves`]), every blend step, bent object of
/// an envelope, copy of a repeat, piece of a gradient mesh and member of an Intertwine made (with the
/// copies of members it raises), every object of a placed document's art, in the files placed in it
/// too, and every object cut to a clipping path. A symbol that holds instances of another repeats
/// that symbol's art at every level, so art with few visible objects can still take this many steps.
pub(super) const MAX_WORK: usize = 1 << 18;

/// The most times resolving one 3D effect's art may cut an image's frame to a clipping path to
/// learn whether the clip shows any of it ([`Resolver::hidden`]).
pub(super) const MAX_IMAGE_CUTS: usize = 1024;

/// The area, in square points, under which what a clip shows of an image's frame counts as nothing:
/// the sliver left where the frame only touches the clipping path.
const SHOWN_AREA: f64 = 1e-9;

/// The precision an image's frame is cut to a clipping path with: the cut drops pieces narrower
/// than this, so it is far below [`po::DEFAULT_PRECISION`], and a strip of the image much
/// narrower than a hundredth of a point still counts as shown.
const CUT_PRECISION: f64 = 1e-6;

/// What [`left_out_graphics`] gives for a 3D effect on a fill or stroke of type.
pub(super) const LETTERS_ALONE: &str =
    "A 3D effect on a fill or stroke of type leaves out the inline graphics. Apply the effect to the type itself to build them too.";

/// The error for an image a 3D effect is asked to build from.
pub(crate) fn image_refusal(label: &str) -> String {
    format!("{label} can't build a solid from an image: trace it first with Object › Image Trace › Make.")
}

/// [`image_refusal`] for an image in the art of the placed file `file`.
fn placed_image_refusal(label: &str, file: &str) -> String {
    format!(
        "{label} can't build a solid from an image in the placed document \"{file}\": trace it first with Object › Image Trace › Make in that file."
    )
}

/// The quads each side of a gradient mesh's patch is cut into for its pieces, as Expand cuts it.
const MESH_SUBDIVISION: usize = 8;

/// Is `n` a live object whose evaluated art a 3D effect builds solids from: a blend, an envelope, a
/// repeat, a gradient mesh, an Intertwine or a placed document? Not a placed document that Outline
/// mode shows as its box crossed from corner to corner ([`vectorcraft_doc::placed_document::Crossed`]):
/// that box is no art of its file.
pub(crate) fn resolves_live(n: &Node) -> bool {
    match n.kind {
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Mesh(_) | NodeKind::Intertwine { .. } => true,
        NodeKind::PlacedDocument(_) => !vectorcraft_doc::placed_document::crossed(),
        _ => false,
    }
}

/// Does `n` show a placed document ([`any_placed_document`])? No placed document of a document without
/// images has a file, so none counts there.
pub fn shows_placed_document(symbols: &SymbolBoxes, n: &Node) -> bool {
    !symbols.document().images.is_empty() && any_placed_document(symbols, n, &mut |_| true)
}

/// Is `test` true of a placed document that `n` holds, in it, in the opacity masks of the objects in
/// it, or in the art of the symbols they show? In an envelope whose Distort Pattern Fills makes tiles
/// part of its art, the art of the patterns that objects paint with counts too. Patterns that the
/// tiles paint with stay fills, so their art does not, unless another such envelope around that one
/// makes their tiles part of its art.
pub fn any_placed_document(symbols: &SymbolBoxes, n: &Node, test: &mut dyn FnMut(&PlacedDocument) -> bool) -> bool {
    /// Whether `around` is the first or the largest number given for `name`.
    fn rises<'a>(most: &mut HashMap<&'a str, usize>, name: &'a str, around: usize) -> bool {
        let rises = most.get(name).is_none_or(|m| *m < around);
        if rises {
            most.insert(name, around);
        }
        rises
    }
    // The symbols and the patterns walked, with the most such envelopes around them so far: fewer
    // make no more tiles part of the art.
    let (mut seen, mut patterns) = (HashMap::new(), HashMap::new());
    // The objects left, each with how many envelopes around it have still to make tiles of its fills.
    let mut left = vec![(n, 0usize)];
    while let Some((n, around)) = left.pop() {
        let mut inside = around;
        let mut symbol = |name: &str| {
            if let Some(s) = symbols.symbol(name)
                && rises(&mut seen, &s.name, around)
            {
                left.push((&s.art, around));
            }
        };
        match &n.kind {
            NodeKind::PlacedDocument(p) if test(p) => return true,
            NodeKind::SymbolInstance { symbol: name, .. } => symbol(name),
            NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).for_each(|i| symbol(&i.symbol)),
            // A symbol whose art holds an instance of itself in an envelope would count without end.
            // Envelopes in symbols nest past the depth of one symbol's art, up to the drawn depth.
            NodeKind::Envelope { options, .. } if options.patterns() => inside = (around + 1).min(vectorcraft_doc::depth::MAX_DRAWN_DEPTH),
            _ => {}
        }
        if inside > 0 {
            for paint in node_paints(n).chain(override_paints(n)) {
                if let Paint::Pattern { pattern, .. } = paint
                    && rises(&mut patterns, pattern, inside)
                    && let Some(def) = symbols.document().pattern(pattern)
                {
                    left.extend(def.art.iter().map(|a| (&**a, inside - 1)));
                }
            }
        }
        if let Some(m) = &n.extras().mask {
            // An envelope bends a linked mask with the object and leaves an unlinked one as it is.
            left.push((&m.art, if m.linked { around } else { 0 }));
        }
        left.extend(n.children().into_iter().flatten().map(|c| (&**c, inside)));
    }
    false
}

/// `doc` as commands give it to the 3D effects of `nodes`: with the files of the placed documents that
/// `nodes` show read and their resources added ([`Document::with_placed_art_of`]) when there are any, so
/// that the solids build from their art and their faces find its patterns. The
/// colors of that art link to the swatches of its file
/// ([`Document::separate_placed_swatches`]), not to different ones of `doc` with the same names, and
/// the brushed strokes in its symbols and patterns name that file ([`BrushOwners`]). A linked file that
/// was replaced by another one is not read again until it changes ([`KnownFiles`]).
/// Drawing uses the files read already ([`Document::with_read_resources`]) and does not call this.
pub fn three_d_document<'d, 'n>(doc: &'d Document, nodes: impl IntoIterator<Item = &'n Node>) -> Cow<'d, Document> {
    // No placed document of a document without images has a file.
    if doc.images.is_empty() {
        return Cow::Borrowed(doc);
    }
    let symbols = doc.symbol_boxes();
    let mut keys = HashSet::new();
    for n in nodes {
        any_placed_document(&symbols, n, &mut |p| {
            keys.insert(p.key.clone());
            false
        });
    }
    if keys.is_empty() {
        return Cow::Borrowed(doc);
    }
    let mut own = doc.clone();
    own.separate_placed_swatches();
    let _brushes = BrushOwners::name();
    let _known = KnownFiles::skip();
    Cow::Owned(own.with_placed_art_of(&keys).into_owned())
}

/// Is `n` a symbol instance, a live object [`resolves_live`] takes, a clipping group or layer or a
/// compound shape?
pub(crate) fn resolves(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) || resolves_live(n) || n.clips() || n.is_compound_shape()
}

/// Is `n` a compound shape with paint of its own, which builds from the area of its members? One
/// without paint builds from the members in their own paint.
fn builds_area(n: &Node) -> bool {
    n.is_compound_shape() && n.appearance.items.iter().any(crate::paints)
}

/// Is `n` type that shows inline graphics?
fn shows_graphics(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().filter_map(|run| run.inline.as_ref()).any(|art| !art.symbol.is_empty()))
}

/// Is `n` the art of an inline graphic, which the solids of its type leave out when it builds none?
fn is_graphic(n: &Node) -> bool {
    n.extras().inline_art && is_container(n)
}

/// Do the 3D effects of `n` build from its letters alone: is `n` type with them on its fills and strokes, and
/// none on the type itself? `fx` is one that is checked for the type itself.
fn builds_letters(n: &Node, fx: Option<Fx<'_>>) -> bool {
    matches!(n.kind, NodeKind::Text(_)) && fx.is_none() && !n.appearance.effects.iter().any(|e| e.visible && is_three_d(&e.id))
}

/// Do the solids of the 3D effects of `n` take the inline graphics of the type in `n`, `n` itself included? An
/// effect on a fill or stroke of type builds from the letters alone. A graphic that builds no solid
/// ([`solids_leave_out`]) is left out of the others too.
pub fn solids_take_graphics(n: &Node) -> bool {
    !builds_letters(n, None)
}

/// Is `n`, or a visible member of `n` at any depth of its groups and layers, one [`resolves`] takes, type
/// that shows inline graphics, or the art of one?
pub(super) fn needs(n: &Node) -> bool {
    let mut stack = vec![n];
    while let Some(n) = stack.pop() {
        if resolves(n) || shows_graphics(n) || is_graphic(n) {
            return true;
        }
        if is_container(n) {
            stack.extend(n.editing_children().iter().filter(|c| c.visible).map(|c| &**c));
        }
    }
    false
}

/// `n` as a 3D effect builds from it: unchanged when neither it nor a visible member of its groups
/// is one [`resolves`] takes or type with inline graphics, otherwise a group with `n`'s id, appearance
/// and transparency holding that art (a symbol instance's symbol art from `doc`). A Shaper group
/// becomes a plain group without its original shapes, which are not drawn, so the first piece of the
/// art made from it is not taken for them. An error names what can't be resolved: an image, a missing
/// symbol, a placed document whose file isn't read, art nested or numbering past the limits, or a
/// clipping path too complex to cut the art with. In an inline graphic, these leave out the graphic
/// alone ([`left_out_graphics`]). `label` is the effect's name. The art is cut for the solid effect
/// `n` carries ([`resolve_for`]).
pub(crate) fn resolve<'a>(doc: Option<&Document>, n: &'a Node, label: &str) -> Result<Cow<'a, Node>, String> {
    resolve_for(doc, n, label, carried_solid(n))
}

/// The id and parameters of a 3D effect.
type Fx<'a> = (&'a str, &'a serde_json::Value);

/// The Extrude & Bevel, Inflate or Rotate effect `n` carries.
fn carried_solid(n: &Node) -> Option<Fx<'_>> {
    super::solid(&n.appearance.effects).map(|(_, fx)| (fx.id.as_str(), &fx.params))
}

/// [`resolve`] for the 3D effect `fx` that builds from `n`, `None` for the Revolve it carries.
/// Rotate turns every fill, so each fill a clipping path cuts keeps its own place among the strokes. The other
/// effects build from the top fill, and the fills cut go together in the top fill's place. The
/// Pathfinder effects of an object that they do nothing on ([`ignores_pathfinder`]) are hidden in the
/// group: they keep their places in the list, by which callers name the 3D effect.
pub(crate) fn resolve_for<'a>(doc: Option<&Document>, n: &'a Node, label: &str, fx: Option<Fx<'_>>) -> Result<Cow<'a, Node>, String> {
    resolve_with(doc, n, label, fx, (false, false), &mut LeftOut::default())
}

/// [`resolve_for`] for a 3D effect `fx` on a fill or stroke of `n`, which builds from the letters of type
/// alone.
pub(super) fn resolve_for_item<'a>(doc: Option<&Document>, n: &'a Node, label: &str, fx: Fx<'_>) -> Result<Cow<'a, Node>, String> {
    if shows_graphics(n) { Ok(recolored(doc, n, false)) } else { resolve_for(doc, n, label, Some(fx)) }
}

/// [`resolve`] for the 3D effects of `n` itself (`item` `None`), or for those on its fill or stroke `item`,
/// which build from the letters of type alone, as [`resolve_for_item`] does.
pub(super) fn resolve_at<'a>(doc: Option<&Document>, n: &'a Node, item: Option<usize>) -> Result<Cow<'a, Node>, String> {
    if item.is_some() && shows_graphics(n) { Ok(recolored(doc, n, false)) } else { resolve(doc, n, "") }
}

/// The plain art of `n` for its Revolve (`revolves`) or its other 3D effect, with the object's own color
/// adjustments applied.
pub(super) fn resolve_recolored<'a>(doc: Option<&Document>, n: &'a Node, revolves: bool) -> Result<Cow<'a, Node>, String> {
    let fx = if revolves { None } else { carried_solid(n) };
    resolve_with(doc, n, "", fx, (false, true), &mut LeftOut::default())
}

/// The inline graphics that a caller asks about: those of some of the type in a solid.
struct Sought<'a> {
    doc: &'a Document,
    /// The type with the graphics.
    texts: HashSet<NodeId>,
    /// The text run of the one graphic asked about, `None` for all of them.
    run: Option<usize>,
    /// The symbol instances and live objects in the object and around it. The solid can hold copies of their type
    /// under ids that the document does not have.
    copiers: HashSet<NodeId>,
}

/// Does a solid hold the art of `n` as copies: is `n` a symbol instance or a live object?
fn copies_art(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) || resolves_live(n)
}

impl<'a> Sought<'a> {
    /// The graphics of the type in the object that `around` ends with, after the objects around it, or only the one
    /// in text run `run` of that object.
    fn of(doc: &'a Document, around: &[&Node], run: Option<usize>) -> Self {
        let mut copiers: HashSet<NodeId> = around.iter().filter(|n| copies_art(n)).map(|n| n.id).collect();
        let mut texts = HashSet::new();
        if let Some(object) = around.last() {
            object.walk(&mut |n| {
                if copies_art(n) {
                    copiers.insert(n.id);
                }
                if shows_graphics(n) {
                    texts.insert(n.id);
                }
            });
        }
        Self { doc, texts, run, copiers }
    }

    /// Does the object show no inline graphic?
    fn is_empty(&self) -> bool {
        self.texts.is_empty() && self.copiers.is_empty()
    }

    /// Is the graphic in `run` of type `text` one of them? `None` for a run that is not known. `copier` is the
    /// instance or live object whose art holds the type.
    fn takes(&self, (text, run): GraphicAt, copier: Option<NodeId>) -> bool {
        if self.texts.contains(&text) {
            return self.run.is_none() || run.is_none() || run == self.run;
        }
        copier.is_some_and(|id| self.copiers.contains(&id)) && self.doc.node(text).is_none()
    }
}

/// The type and the text run of an inline graphic, `None` for a run that is not known and for all the graphics of
/// the type.
type GraphicAt = (NodeId, Option<usize>);

/// What [`resolve_with`] tells of the inline graphics that are left out.
#[derive(Default)]
struct LeftOut<'a> {
    /// The graphics asked about, `None` for all of them.
    sought: Option<&'a Sought<'a>>,
    /// Why the first of them that is left out builds no solid.
    why: Option<String>,
    /// The graphics that are left out, of the type that the solid does not hold as a copy.
    graphics: Vec<GraphicAt>,
}

/// Why the solids of `n` leave out an inline graphic of its type, in English, to be translated when displayed.
/// `None` when they leave none out, for an object without a 3D effect and for one whose solids can't be built.
pub fn left_out_graphics(doc: &Document, n: &Node) -> Option<String> {
    if doc.symbols.is_empty() || !makes_solid(n) {
        return None;
    }
    drawn_left_out(doc, n).flatten()
}

/// [`left_out_graphics`] for `n`, an object with a 3D effect, and `None` when its solids can't be built, so that the
/// objects in it are drawn.
pub fn drawn_left_out(doc: &Document, n: &Node) -> Option<Option<String>> {
    drawn_left_out_of(doc, n, None)
}

/// [`drawn_left_out`] for the graphics `sought`, `None` for all of them.
fn drawn_left_out_of(doc: &Document, n: &Node, sought: Option<&Sought<'_>>) -> Option<Option<String>> {
    graphics_left_out(doc, n, sought).ok().filter(|_| draws_solid(doc, n))
}

/// [`left_out_graphics`] for the graphics in the object that `around` ends with, after the objects around it from
/// the outermost one in. The outermost of them whose solids can be built draws them, so an effect that can't
/// build leaves the answer to the next one. With `run`, the object is type, and only the graphic in that text run
/// of it counts.
pub fn left_out_where_drawn(doc: &Document, around: &[&Node], run: Option<usize>) -> Option<String> {
    let object = *around.last()?;
    if doc.symbols.is_empty() || !around.iter().any(|n| makes_solid(n)) {
        return None;
    }
    let sought = Sought::of(doc, around, run);
    if sought.is_empty() {
        return None;
    }
    // All the graphics in the solids of the object itself are its own.
    let all = |n: &Node| run.is_none() && std::ptr::eq(n, object);
    let mut solids = around.iter().copied().filter(|n| makes_solid(n));
    solids.find_map(|n| drawn_left_out_of(doc, n, (!all(n)).then_some(&sought))).flatten()
}

/// Do the solids of `n`, an object with a 3D effect, build within the limits, so that they are drawn?
fn draws_solid(doc: &Document, n: &Node) -> bool {
    super::rendered::three_d_bounds_art_in(Some(doc), n).is_some()
}

/// [`left_out_graphics`] for `n`, an object with a 3D effect, and the graphics `sought`, `None` for all of them. An
/// error when its solids can't be built from its art.
fn graphics_left_out(doc: &Document, n: &Node, sought: Option<&Sought<'_>>) -> Result<Option<String>, String> {
    if builds_letters(n, None) {
        return Ok(shows_graphics(n).then(|| LETTERS_ALONE.into()));
    }
    let revolves = builds_revolve(n);
    let fx = if revolves { None } else { carried_solid(n) };
    let mut left_out = LeftOut { sought, ..LeftOut::default() };
    resolve_with(Some(doc), n, built_label(n, revolves), fx, (false, false), &mut left_out)?;
    Ok(left_out.why.map(|why| format!("An inline graphic is left out of the solid. {why}")))
}

/// The inline graphics that the solids of `n`, an object with a 3D effect, leave out where they stand: each with its
/// type and text run, or type without a run for all of its graphics. The type in the art of a symbol instance or a
/// live object is not looked at, as the solids can hold it more than once. Empty when the solids can't be built.
pub fn graphics_left_out_at(doc: &Document, n: &Node) -> HashSet<(NodeId, Option<usize>)> {
    let fx = if builds_revolve(n) { None } else { carried_solid(n) };
    let mut left_out = LeftOut::default();
    match resolve_with(Some(doc), n, "", fx, (false, false), &mut left_out) {
        Ok(_) => left_out.graphics.into_iter().collect(),
        Err(_) => HashSet::new(),
    }
}

/// Do the solids of type leave out an inline graphic of the symbol of `doc` named `symbol`, as they do one with an
/// image in its art or with art past the limits of one object? No for one that is built without a graphic in the type
/// of its own art, and for a symbol that `doc` does not hold.
pub fn solids_leave_out(doc: &Document, symbol: &str) -> bool {
    let Some(symbol) = doc.symbols.iter().find(|s| s.name == symbol) else { return false };
    let mut art = Node::clone(&symbol.art);
    art.visible = true;
    let mut graphic = Node::group(NodeId(0), vec![Arc::new(art)]);
    graphic.extras_mut().inline_art = true;
    let holder = Node::group(NodeId(0), vec![Arc::new(graphic)]);
    let mut left_out = LeftOut::default();
    let built = resolve_with(Some(doc), &holder, "", None, (false, false), &mut left_out);
    left_out.why.is_some() && built.is_ok_and(|art| !kids(&art).iter().any(|part| is_graphic(part)))
}

/// [`resolve`] for the meshes of the solids, with the gradients of the art placed where it is
/// painted without the 3D effect ([`mesh_paint::settled`]). The color adjustments of the object are applied
/// too, as nothing recolors the meshes afterward.
pub(super) fn resolve_placed<'a>(doc: Option<&Document>, n: &'a Node, label: &str) -> Result<Cow<'a, Node>, String> {
    let resolved = resolve_with(doc, n, label, carried_solid(n), (true, true), &mut LeftOut::default())?;
    Ok(mesh_paint::settled(&resolved, false).map_or(resolved, Cow::Owned))
}

/// [`resolve_for`], with the gradients of art a clipping path cuts placed before the cut when `place`
/// is set. Type in it that an envelope has bent is joined into one object first
/// ([`bent_type::joined`]), as [`Resolver::content`] joins the type that the envelopes in it bend. The color
/// adjustments of its fills, strokes and members are applied, and with `own`, so are those of the object itself.
/// `left_out` is given why the first inline graphic it asks about that is left out builds no solid.
fn resolve_with<'a>(
    doc: Option<&Document>,
    n: &'a Node,
    label: &str,
    fx: Option<Fx<'_>>,
    (place, own): (bool, bool),
    left_out: &mut LeftOut<'_>,
) -> Result<Cow<'a, Node>, String> {
    match bent_type::joined(n) {
        Some(joined) => resolve_plain(doc, &joined, label, fx, (place, own), left_out).map(|art| Cow::Owned(art.into_owned())),
        None => resolve_plain(doc, n, label, fx, (place, own), left_out),
    }
}

/// `n`, art that needs nothing resolved, with the color adjustments that [`resolve_with`] applies.
fn recolored<'a>(doc: Option<&Document>, n: &'a Node, own: bool) -> Cow<'a, Node> {
    let plain = without_originals(n);
    crate::adjust::solid_source_recolored(doc, &plain, own).map_or(plain, Cow::Owned)
}

/// The plain art of `n` with its fill, stroke and member adjustments applied, and with `own` also
/// its object adjustments. Swatches come from the document that supplies the art, with its placed resources.
/// Type stays type when its 3D effects build from its letters alone ([`builds_letters`]), also because none of its
/// inline graphics builds a solid.
fn resolve_plain<'a>(
    doc: Option<&Document>,
    n: &'a Node,
    label: &str,
    fx: Option<Fx<'_>>,
    (place, own): (bool, bool),
    left_out: &mut LeftOut<'_>,
) -> Result<Cow<'a, Node>, String> {
    if !needs(n) || builds_letters(n, fx) {
        return Ok(recolored(doc, n, own));
    }
    let _shapes = crate::TypeOnOnePath::enter();
    let every_fill = fx.is_some_and(|(id, _)| super::is_plane(id));
    let unmounted = doc.is_some_and(|d| shows_placed_document(&d.symbol_boxes(), n));
    let sought = left_out.sought;
    let resolver = |room| Resolver {
        host: doc,
        unmounted,
        mounted: None,
        label,
        every_fill,
        place,
        room,
        leaves: 0,
        work: 0,
        nodes: Default::default(),
        cuts: 0,
        apart: false,
        shown: None,
        file: None,
        inlines: 0,
        measured: Default::default(),
        runs: Default::default(),
        graphic: None,
        copier: copies_art(n).then_some(n.id),
        wasted: 0,
        left_out: None,
        graphics_out: vec![],
        sought,
        sought_out: None,
    };
    let room = Room::of(n, fx.map_or(crate::REVOLVE, |(id, _)| id));
    let charges = PlacementCharges::now();
    let mut r = resolver(room);
    // The effect builds from the outlines of the objects, not from the faces that 3D effects in them draw.
    let mut children = crate::group::keeping_three_d_members(|| r.content(n, 0));
    // Are the solids of the pieces, after the geometry effects before the 3D effect, past the limits
    // of one object? The shapes are only measured here, so they take nothing from a limit on the
    // objects of the result: those the solids are built from do.
    let past = |kids: &[Arc<Node>]| {
        let Some(fx) = fx else { return false };
        let measured = PlacementCharges::now();
        let shapes = members_apart(&Node::group(n.id, kids.to_vec()), label, room).map(|mut shapes| {
            let effects = &n.appearance.effects;
            let before = super::solid(effects).and_then(|(index, _)| effects.get(..index)).unwrap_or(effects);
            carried::reshape(before, &mut shapes, &GeomContext::of(n), room);
            shapes
        });
        measured.take_back();
        shapes.is_ok_and(|shapes| carried::past_limits(fx, &shapes))
    };
    let refused = match &children {
        Ok(kids) => r.apart && (r.left_out.is_some() || past(kids)),
        Err(_) => r.apart,
    };
    if refused {
        // Art past the limits with its copies apart may fit them with the copies as one outline.
        charges.take_back();
        // The resources of the placed files added for the first try serve this one too.
        r = Resolver { unmounted: r.unmounted, mounted: r.mounted.take(), ..resolver(room.none()) };
        children = crate::group::keeping_three_d_members(|| r.content(n, 0));
    }
    #[cfg(test)]
    WORK.with(|w| w.set(r.work));
    let children = children?;
    if left_out.why.is_none() {
        left_out.why = if sought.is_some() { r.sought_out.take() } else { r.left_out.take() };
    }
    left_out.graphics.append(&mut r.graphics_out);
    if matches!(n.kind, NodeKind::Text(_)) && !children.iter().any(|c| is_graphic(c)) {
        return Ok(recolored(doc, n, own));
    }
    let mut out = n.clone();
    out.extras_mut().shaper = None;
    out.extras_mut().compound_shape = false;
    out.kind = NodeKind::Group { children, clip: false };
    if ignores_pathfinder(n) {
        for e in out.appearance.effects.iter_mut().filter(|e| is_pathfinder(&e.id)) {
            e.visible = false;
        }
    }
    Ok(Cow::Owned(crate::adjust::solid_source_recolored(r.doc(), &out, own).unwrap_or(out)))
}

/// `n`, or when it is a Shaper group a plain group of the shapes it draws.
fn without_originals(n: &Node) -> Cow<'_, Node> {
    if n.extras().shaper.is_none() {
        return Cow::Borrowed(n);
    }
    let mut out = n.clone();
    out.extras_mut().shaper = None;
    if let Some(children) = out.children_mut() {
        *children = n.editing_children().to_vec();
    }
    Cow::Owned(out)
}

/// Do the Pathfinder effects of `n`, an object that a group stands for here, do nothing, on its 3D art
/// either? Those of a clip group and a symbol instance do. Those of a clipping layer run on the layer, and
/// those of a live object combine the faces of its 3D art ([`Node::has_faces`]).
fn ignores_pathfinder(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { clip: true, .. } | NodeKind::SymbolInstance { .. })
}

/// `art`, the art a 3D effect of `n` built from [`resolve_for`]'s group, without the Pathfinder
/// effects of an object that they do nothing on ([`ignores_pathfinder`]), which that group holds hidden.
pub(crate) fn without_idle_pathfinder(n: &Node, mut art: Node) -> Node {
    if ignores_pathfinder(n) {
        art.appearance.effects.retain(|e| !is_pathfinder(&e.id));
    }
    art
}

#[cfg(test)]
thread_local! {
    /// The objects the last [`resolve`] on this thread visited or made ([`Resolver::work`]).
    pub(super) static WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Resolver<'a> {
    /// The document the art is in.
    host: Option<&'a Document>,
    /// Does the art show a placed document whose resources [`Self::mount`] has still to look for?
    unmounted: bool,
    /// `host` with the resources of its placed files that it lacks, once [`Self::mount`] has added
    /// them.
    mounted: Option<Document>,
    label: &'a str,
    /// Does each fill a clipping path cuts become a piece of its own ([`resolve_for`])?
    every_fill: bool,
    /// Are the gradients of art a clipping path cuts placed before the cut ([`resolve_placed`])?
    place: bool,
    /// The most shapes the copies of one Transform effect in a clipping group are cut as, each with
    /// its own paints ([`carried::reshape`]).
    room: Room,
    /// The objects other than groups and layers kept so far, counted against [`MAX_MEMBERS`].
    leaves: usize,
    /// The objects visited or made so far, counted against [`MAX_WORK`].
    work: usize,
    /// The symbol art in the members drawn on a plane ([`Self::draw_on_plane`]).
    nodes: crate::reshape::SymbolNodes,
    /// The image frames cut to clipping paths so far, counted against [`MAX_IMAGE_CUTS`].
    cuts: usize,
    /// Was a Transform effect's copy cut as a shape of its own?
    apart: bool,
    /// Inside clipping groups, what their clipping paths show together.
    shown: Option<Shown>,
    /// Inside the art of a placed document, the name of its file, for the refusal of an image there.
    file: Option<String>,
    /// How many inline graphics, one inside another, hold the art being listed.
    inlines: u32,
    /// The bounds of the symbols that inline graphics show, measured once for all the type in the art.
    measured: InlineMeasured,
    /// The text runs of the inline graphics that are listed next ([`Self::graphic`]), in their order. Empty for
    /// graphics that the evaluation of a live object made.
    runs: std::vec::IntoIter<usize>,
    /// The type and the text run of the inline graphic being listed, the outermost of those one inside another.
    graphic: Option<GraphicAt>,
    /// The symbol instance or live object whose art is being listed, the outermost of those one inside another.
    copier: Option<NodeId>,
    /// The objects visited for graphics that then passed [`MAX_WORK`] and are not in [`Self::work`]. Past that
    /// limit too, no more graphics are listed.
    wasted: usize,
    /// Why the first inline graphic left out builds no solid ([`Self::graphic`]).
    left_out: Option<String>,
    /// The graphics left out of type that is in no art of [`Self::copier`].
    graphics_out: Vec<GraphicAt>,
    /// The graphics that the caller asks about, and why the first of them that is left out builds no solid.
    sought: Option<&'a Sought<'a>>,
    sought_out: Option<String>,
}

/// The inline graphics of one text ([`Resolver::placed_graphics`]).
struct PlacedGraphics {
    /// The art of each, in a group with the id of the text.
    graphics: Vec<Arc<Node>>,
    /// The text run of each of `graphics`.
    runs: Vec<usize>,
    /// The text runs of the graphics that take more objects than there is room for.
    over: Vec<usize>,
    /// How many objects were read and copied for the graphics.
    made: usize,
    /// The text with the current sizes of the graphics, when it holds other ones.
    resolved: Option<TextObject>,
}

/// The clipping paths around the art being listed, outermost first, with the box of what they
/// show together.
#[derive(Clone)]
struct Shown {
    bounds: Rect,
    clips: Vec<Arc<(PathData, FillRule)>>,
}

impl Resolver<'_> {
    /// The document that the symbols of the art are looked up in. The art of a placed document names
    /// the resources of its file under names of their own, so they are never taken for those of the
    /// host, nor those of the host for the file's, whichever art is being resolved.
    fn doc(&self) -> Option<&Document> {
        self.mounted.as_ref().or(self.host)
    }

    /// Before a live object that can hold a placed document is evaluated: add the resources of the
    /// placed files read already to [`Self::doc`] when the art shows one, once for all the art. No
    /// file is read for it.
    fn mount(&mut self) {
        if std::mem::take(&mut self.unmounted) {
            self.mounted = self.host.and_then(Document::with_read_resources);
            self.measured = InlineMeasured::default();
        }
    }

    /// Count `steps` more objects visited or made, or an error past [`MAX_WORK`] or when they do not
    /// fit the steps left for all 3D geometry ([`spend_face_work`], an object counted as a face).
    fn spend(&mut self, steps: usize) -> Result<(), String> {
        self.work = self.work.saturating_add(steps);
        if self.work > MAX_WORK || !spend_face_work(steps) {
            return Err(self.too_much_work());
        }
        Ok(())
    }

    /// Count `anchors` anchors just made among the steps left for all 3D geometry, or an error when
    /// they do not fit.
    fn spend_anchors(&self, anchors: usize) -> Result<(), String> {
        if spend_geometry_work(anchors.saturating_mul(ANCHOR_WORK)) { Ok(()) } else { Err(self.too_much_work()) }
    }

    /// Count cutting `area` to `clip` among the steps left for all 3D geometry before it is done
    /// ([`spend_boolean_work`]), or an error when it does not fit.
    fn spend_cut(&self, area: &PathData, clip: &PathData) -> Result<(), String> {
        if spend_boolean_work([area, clip]) { Ok(()) } else { Err(self.too_much_work()) }
    }

    /// Count `shapes` more shapes that Transform effects' copies are cut as, or an error past
    /// [`MAX_MEMBERS`].
    fn count_apart(&mut self, shapes: usize) -> Result<(), String> {
        self.apart |= shapes > 0;
        self.leaves = self.leaves.saturating_add(shapes);
        if self.leaves > MAX_MEMBERS {
            return Err(self.too_many());
        }
        Ok(())
    }

    fn too_much_work(&self) -> String {
        format!("{} can't build solids from this art: its symbol instances, live objects and clipping groups hold too many objects", self.label)
    }

    /// The error for an image in the art, which names the placed file that holds it.
    fn no_images(&self) -> String {
        match &self.file {
            Some(file) => placed_image_refusal(self.label, file),
            None => image_refusal(self.label),
        }
    }

    /// `f` run on the art of `c`. The effects of an object or group can move its art into a clip,
    /// so inside one with effects no image is left out for lying outside the clip ([`Self::shown`]).
    fn inside<T>(&mut self, c: &Node, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        if !has_effects(c) {
            return f(self);
        }
        let outer = self.shown.take();
        let out = f(self);
        self.shown = outer;
        out
    }

    /// Does the plain image `c` lie wholly outside what the clips around it show together, each
    /// clipping path with its own fill rule? Its frame, the quadrilateral of its corners
    /// ([`Node::image_corners`]: a distorted image's corners, else the pixel rectangle as its
    /// transform places it), is cut to each clip in turn until nothing is left. An error when a
    /// cut fails or the cuts pass [`MAX_IMAGE_CUTS`]: the image may show, so it can't be left out.
    fn hidden(&mut self, c: &Node) -> Result<bool, String> {
        let Some(shown) = &self.shown else { return Ok(false) };
        let Some(corners) = c.image_corners() else { return Ok(false) };
        let Some(b) = c.visual_bounds() else { return Ok(true) };
        if b.intersect(shown.bounds).area() <= 0.0 {
            return Ok(true);
        }
        if corners.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
            return Err(self.no_images());
        }
        let clips = shown.clips.clone();
        let mut left = PathData::single(SubPath::polyline(&corners, true));
        for clip in clips {
            let Some(here) = clip.0.bounds() else { return Ok(true) };
            if left.bounds().is_none_or(|l| l.intersect(here).area() <= 0.0) {
                return Ok(true);
            }
            self.cuts += 1;
            if self.cuts > MAX_IMAGE_CUTS {
                return Err(self.too_much_work());
            }
            self.spend(1)?;
            self.spend_cut(&left, &clip.0)?;
            left =
                po::try_boolean(&left, FillRule::NonZero, &clip.0, clip.1, po::BoolOp::Intersect, CUT_PRECISION).map_err(|_| self.too_complex())?;
            if left.subpaths.iter().all(|s| s.area().abs() <= SHOWN_AREA) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Draw `member`, a group of the flat art of a symbol instance with the instance's geometry
    /// effects, on the plane of `h`. The live art and symbol art in it are counted before they are made,
    /// as [`Self::content`] counts those of a member that is on no plane, out of what [`MAX_WORK`] has
    /// left, and an error is given for art past a limit and for a placed document whose file isn't read.
    fn draw_on_plane(&mut self, member: &mut Node, h: craft_geom::Homography) -> Result<(), String> {
        self.mount();
        let doc = self.doc();
        // Its geometry effects may leave fewer objects, so only without them do these count.
        if !has_effects(member) {
            let fewest = fewest_solid_members(doc, kids(member), 0, false).0;
            if self.leaves.saturating_add(fewest) > MAX_MEMBERS {
                return Err(self.too_many());
            }
        }
        if let Some(file) = unread_file(doc, member, &mut HashSet::new(), 0) {
            return Err(unread(self.label, &file));
        }
        let mut left = MAX_WORK.saturating_sub(self.work);
        self.nodes.restart_with(left as u64);
        let nodes = &self.nodes;
        let drawn =
            vectorcraft_doc::live::with_inner_placement_work(&mut left, || (crate::reshape::draw_instance_on_plane(doc, member, h, nodes, true), 0));
        self.work = MAX_WORK - left;
        if drawn.is_some_and(|(complete, _)| complete) { Ok(()) } else { Err(self.too_much_work()) }
    }

    /// The art `n`, an object that [`resolves`] takes or a group holding one, shows, as the members
    /// of a plain group. Type that an envelope bends is one object in it ([`bent_type::joined`]). The
    /// copies of a blend and of a repeat hold their envelopes as they are, and each is bent when it is
    /// listed.
    fn content(&mut self, n: &Node, depth: usize) -> Result<Vec<Arc<Node>>, String> {
        let label = self.label;
        if depth > MAX_DEPTH {
            return Err(self.too_deep());
        }
        self.spend(1)?;
        match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => {
                let missing = || missing_symbol(label, symbol);
                let doc = self.doc().ok_or_else(missing)?;
                let sym = doc.symbols.iter().find(|s| s.name == *symbol).ok_or_else(missing)?;
                // Counted before the art is placed, so a symbol past the limit is never copied:
                // first its own objects, which the instance's overrides keep, then the most
                // objects placing makes, with those overrides and the symbol's 9-slice guides.
                if self.work.saturating_add(sym.art.count_with_masks()) > MAX_WORK {
                    return Err(self.too_much_work());
                }
                let anchors = anchors_to_place(&sym.art);
                self.spend_anchors(anchors)?;
                let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
                let slices = doc.symbol_slice_map(symbol, *xf);
                let most = slices.as_ref().map_or(art.count_with_masks() as u64, |m| m.most_placed(&art, doc));
                if (self.work as u64).saturating_add(most) > MAX_WORK as u64 {
                    return Err(self.too_much_work());
                }
                let mut placed = doc.place_symbol_art(symbol, &art, *xf).ok_or_else(missing)?;
                // The guides place a copy of an object that crosses them in each cell it reaches,
                // with the masks that move with it. The copies past the first count once they are made.
                if slices.is_some() {
                    self.spend_anchors(anchors_to_place(&placed).saturating_sub(anchors))?;
                }
                // A member in perspective shows on its plane, its own geometry effects applied first
                // ([`Self::list`] leaves them out). An instance with a 3D effect of its own, a member or
                // the one the solid is made for, has the solid of its flat art.
                if let Some(h) = n.projection().filter(|_| depth > 0 && !makes_solid(n)) {
                    let mut member = Node::group(n.id, vec![Arc::new(placed)]);
                    member.appearance.effects = crate::reshape::geometry_effects(n).into_iter().cloned().collect();
                    self.draw_on_plane(&mut member, h)?;
                    placed = member;
                }
                Ok(self.list(&[Arc::new(placed)], depth + 1)?.0)
            }
            NodeKind::Text(t) => {
                let outer = std::mem::take(&mut self.runs);
                let members = self.type_parts(n, t)?;
                let listed = self.list(&members, depth + 1);
                self.runs = outer;
                Ok(listed?.0)
            }
            NodeKind::Blend { children, spec } => {
                // Counted before the steps are made, so a blend past the limit is never expanded.
                let made = vectorcraft_doc::blend::blend_steps(children, spec).into_iter().fold(children.len(), usize::saturating_add);
                if self.leaves.saturating_add(made) > MAX_MEMBERS {
                    return Err(self.too_many());
                }
                self.spend(made)?;
                self.mount();
                let steps: Vec<Arc<Node>> = crate::expand_live(self.doc(), n).into_iter().map(Arc::new).collect();
                self.spend_anchors(anchors_of(&steps))?;
                Ok(self.list(&steps, depth + 1)?.0)
            }
            NodeKind::Mesh(m) => {
                // Each piece builds a solid of its own, so a mesh of more pieces than are left is
                // refused before they are all cut. The quads they are cut from count before that among
                // the steps left for all 3D geometry.
                let room = MAX_MEMBERS.saturating_sub(self.leaves);
                let patches = (m.rows as usize).saturating_mul(m.cols as usize).min(room);
                if !spend_face_work(patches.saturating_mul(MESH_SUBDIVISION * MESH_SUBDIVISION)) {
                    return Err(self.too_much_work());
                }
                let pieces = m.pieces_within(MESH_SUBDIVISION, room).ok_or_else(|| self.too_many())?;
                self.spend(pieces.len())?;
                let pieces: Vec<Arc<Node>> = vectorcraft_doc::live::mesh_piece_nodes(m, pieces).into_iter().map(Arc::new).collect();
                Ok(self.list(&pieces, depth + 1)?.0)
            }
            NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
                // Counted before the copies are made, as a blend's steps are. An envelope makes those
                // of the repeats and blends in it as it bends them.
                let made = match &n.kind {
                    NodeKind::Repeat(r) => r.instances(self.doc()),
                    NodeKind::Envelope { content, .. } => fewest_solid_members(self.doc(), content, 0, false).0,
                    _ => 0,
                };
                if self.leaves.saturating_add(made) > MAX_MEMBERS {
                    return Err(self.too_many());
                }
                self.evaluated(n, depth)
            }
            NodeKind::PlacedDocument(p) => {
                let Some(read) = p.art_read(self.doc()).0.filter(|read| !read.is_preview()) else {
                    return Err(unread(label, p.link.name()));
                };
                // Counted before the art or the resources of the file are copied. The files placed
                // in it are placed documents in that art, counted in turn.
                if self.work.saturating_add(read.shown_art().count_with_masks()) > MAX_WORK {
                    return Err(self.too_much_work());
                }
                let outer = self.file.replace(p.link.name().to_string());
                let art = self.evaluated(n, depth);
                self.file = outer;
                art
            }
            _ if n.clips() => {
                let Some((first, rest)) = vectorcraft_doc::split_clipping_path(kids(n)) else { return Ok(vec![]) };
                if clip_nested_past(first, MAX_DEPTH.saturating_sub(depth)) {
                    return Err(self.too_deep());
                }
                let clip = Arc::new(clip_area(first));
                // The unions the area takes count before they are made; one that does not fit fails here.
                self.spend_anchors(clip.0.anchor_count())?;
                // An image wholly outside what the clips around it show together draws nothing and
                // is left out.
                let here = clip.0.bounds().unwrap_or(Rect::ZERO);
                let outer = self.shown.take();
                let mut inner_shown = outer.clone().unwrap_or(Shown { bounds: here, clips: vec![] });
                inner_shown.bounds = inner_shown.bounds.intersect(here);
                inner_shown.clips.push(clip.clone());
                self.shown = Some(inner_shown);
                let rest: Vec<Arc<Node>> = rest.cloned().collect();
                let listed = self.list(&rest, depth + 1);
                self.shown = outer;
                let (inner, _) = listed?;
                let mut out = vec![];
                for c in &inner {
                    // The cut pieces have the paints of `c` and not its effects.
                    let recolored = crate::adjust::member_recolored(self.doc(), c);
                    let c = recolored.as_ref().unwrap_or(c);
                    let placed = self.place.then(|| mesh_paint::settled(c, true)).flatten();
                    if let Some(c) = self.clipped(placed.as_ref().unwrap_or(c), &clip, depth + 1)? {
                        out.push(Arc::new(c));
                    }
                }
                Ok(out)
            }
            // One path of the shape's area in its own paint, inside the shape's transparency, which
            // the group around it takes.
            _ if builds_area(n) => {
                // Its own objects count before they are combined. The art of the symbols among them
                // takes at most what the limit has left.
                self.spend(n.count_with_masks())?;
                self.mount();
                // Combining the members leaves out an instance without art, which would build an area
                // the shape does not have.
                if let Some(symbol) = symbol_without_art(self.doc(), n) {
                    return Err(missing_symbol(label, symbol));
                }
                let room = MAX_WORK.saturating_sub(self.work);
                let (area, made) = crate::group::compound_shape_area_within(self.doc(), n, room).ok_or_else(|| self.uncombined())?;
                self.spend(made)?;
                if area.is_empty() {
                    return Ok(vec![]);
                }
                let area = shape(n, area, FillRule::NonZero, n.appearance.items.clone());
                Ok(self.list(&[Arc::new(area)], depth + 1)?.0)
            }
            _ => Ok(self.list(n.editing_children(), depth + 1)?.0),
        }
    }

    /// The art that live object `n` evaluates to, listed. Evaluation takes no more objects than
    /// [`MAX_WORK`] has left, and reserves them before it makes them where it can. They and their
    /// anchors count among the steps left for all 3D geometry.
    fn evaluated(&mut self, n: &Node, depth: usize) -> Result<Vec<Arc<Node>>, String> {
        self.mount();
        let mut left = MAX_WORK.saturating_sub(self.work);
        let art = crate::live::expand_live_charged(self.doc(), n, &mut left);
        spend_face_work((MAX_WORK - left).saturating_sub(self.work));
        self.work = MAX_WORK - left;
        let art = art.ok_or_else(|| self.too_much_work())?.into_iter();
        let art: Vec<Arc<Node>> = art.map(|n| Arc::new(bent_type::joined(&n).unwrap_or(n))).collect();
        self.spend_anchors(anchors_of(&art))?;
        Ok(self.list(&art, depth + 1)?.0)
    }

    /// The parts that the solids of type `n` (`t`) are built from: its letters ([`letters_alone`]) and, after
    /// them, the group of each of its inline graphics ([`Self::placed_graphics`]), whose text runs go in [`Self::runs`].
    fn type_parts(&mut self, n: &Node, t: &TextObject) -> Result<Vec<Arc<Node>>, String> {
        let known = std::mem::take(&mut self.measured);
        let Some(doc) = self.doc().filter(|_| self.inlines < MAX_INLINE_DEPTH) else {
            // Type in inline graphics nested as deep as type draws them has none.
            self.measured = known;
            return Ok(vec![Arc::new(letters_alone(n, None))]);
        };
        let bounds = doc.inline_bounds().knowing(known);
        let placed = self.placed_graphics(n, t, doc, &bounds);
        self.measured = if matches!(&placed, Ok(Some(_))) { bounds.into_measured() } else { bounds.into_known() };
        let Some(placed) = placed? else {
            self.note_left_out((n.id, None), self.too_much_work());
            return Ok(vec![Arc::new(letters_alone(n, None))]);
        };
        self.spend(placed.made)?;
        for run in placed.over {
            self.note_left_out((n.id, Some(run)), self.too_much_work());
        }
        self.runs = placed.runs.into_iter();
        Ok(std::iter::once(Arc::new(letters_alone(n, placed.resolved))).chain(placed.graphics).collect())
    }

    /// The inline graphics of type `n` (`t`), each where the type shows it with the `bounds` of `doc`. One whose art
    /// takes more objects than [`MAX_WORK`] has left after those before it is left out alone. `None` when none of them
    /// fits, and when finding their sizes takes more objects than that.
    fn placed_graphics(&self, n: &Node, t: &TextObject, doc: &Document, bounds: &InlineBounds<'_>) -> Result<Option<PlacedGraphics>, String> {
        let room = MAX_WORK.saturating_sub(self.work);
        let Some(measured) = bounds.measure_within(t, room as u64) else { return Ok(None) };
        let t = bounds.resolve(t);
        // Counted before the art is copied, so graphics past the limit are never copied.
        let mut made = usize::try_from(measured).unwrap_or(room);
        let mut sizes: HashMap<*const Symbol, usize> = HashMap::new();
        let (mut runs, mut over) = (vec![], vec![]);
        let graphics = inline_run_pieces(&doc.symbol_boxes(), &t, &vectorcraft_text::laid_out(&t), &mut |run, symbol, placement| {
            let size = *sizes.entry(std::ptr::from_ref(symbol)).or_insert_with(|| symbol.art.count_with_masks());
            let Some(with) = made.checked_add(size).filter(|with| *with <= room) else {
                over.push(run);
                return Ok(None);
            };
            made = with;
            runs.push(run);
            self.spend_anchors(anchors_to_place(&symbol.art))?;
            let mut art = Node::clone(&symbol.art);
            // The canvas draws an inline graphic whatever the visibility of its symbol's art.
            art.visible = true;
            placement.place(&mut art);
            let mut graphic = Node::group(n.id, vec![Arc::new(art)]);
            graphic.extras_mut().inline_art = true;
            Ok::<_, String>(Some(Arc::new(graphic)))
        })?;
        if graphics.is_empty() && !over.is_empty() {
            return Ok(None);
        }
        let resolved = match t {
            Cow::Owned(t) => Some(t),
            Cow::Borrowed(_) => None,
        };
        Ok(Some(PlacedGraphics { graphics, runs, over, made, resolved }))
    }

    /// Keep `why`, the reason the inline graphic `at` (its type and text run) builds no solid, when it is the first.
    /// One in the art of another graphic counts as that one.
    fn note_left_out(&mut self, at: GraphicAt, why: String) {
        if self.graphic.is_none() && self.copier.is_none() {
            self.graphics_out.push(at);
        }
        let at = self.graphic.unwrap_or(at);
        if self.sought_out.is_none() && self.sought.is_some_and(|sought| sought.takes(at, self.copier)) {
            self.sought_out = Some(why.clone());
        }
        self.left_out.get_or_insert(why);
    }

    /// The inline graphic `c` of type, a group that [`is_graphic`] takes, with plain art. `None` when it shows
    /// nothing, and when a solid can't be built from it, which [`Self::left_out`] then tells: the solids of the
    /// type are built without it.
    fn graphic(&mut self, c: &Node, depth: usize) -> Result<Option<Arc<Node>>, String> {
        let (leaves, work) = (self.leaves, self.work);
        let at = (c.id, self.runs.next());
        if self.wasted > MAX_WORK {
            self.note_left_out(at, self.too_much_work());
            return Ok(None);
        }
        let outer = (self.graphic, std::mem::take(&mut self.runs));
        self.graphic = outer.0.or(Some(at));
        self.inlines += 1;
        let listed = self.inside(c, |r| r.list(c.editing_children(), depth + 1));
        self.inlines -= 1;
        (self.graphic, self.runs) = outer;
        let built = listed.and_then(|(kids, _)| {
            let mut graphic = with_effects(wrap(c, kids), c);
            graphic.extras_mut().inline_art = true;
            if all_build(&graphic) { Ok(graphic) } else { members_apart(&graphic, self.label, self.room).map(|_| graphic) }
        });
        match built {
            Ok(graphic) => Ok((!kids(&graphic).is_empty()).then(|| Arc::new(graphic))),
            Err(why) => {
                self.leaves = leaves;
                if self.work > MAX_WORK {
                    // The letters and the rest of the art are built with the room there was before the graphic.
                    self.wasted = self.wasted.saturating_add(MAX_WORK.saturating_sub(work)).saturating_add(1);
                    self.work = work;
                }
                self.note_left_out(at, why);
                Ok(None)
            }
        }
    }

    /// Type `c` with inline graphics as plain art: a group of its parts ([`Self::type_parts`]) with its
    /// transparency and effects, or `c` itself when none of its graphics builds a solid.
    fn type_member(&mut self, c: &Arc<Node>, depth: usize) -> Result<Arc<Node>, String> {
        let parts = self.inside(c, |r| r.content(c, depth))?;
        Ok(if parts.iter().any(|part| is_graphic(part)) { Arc::new(with_effects(wrap(c, parts), c)) } else { c.clone() })
    }

    /// The visible members of `children` as plain art: images refused, guides and the original
    /// shapes of a Shaper group among them left out, objects that [`resolves`] takes resolved into
    /// groups with their transparency and geometry effects, type with inline graphics made a group of
    /// its parts, groups holding them rebuilt. Also whether any member changed: a group whose members
    /// did not is kept as it is. Each object is visited once.
    fn list(&mut self, children: &[Arc<Node>], depth: usize) -> Result<(Vec<Arc<Node>>, bool), String> {
        let mut out = Vec::with_capacity(children.len());
        let mut changed = false;
        for c in children {
            self.spend(1)?;
            if !c.visible || c.is_guide() {
                continue;
            }
            if matches!(c.kind, NodeKind::Image(_)) {
                // Only an image with no effects or fills and strokes of its own is measured by its
                // frame; any other one may draw inside the clip.
                let plain = !has_effects(c) && c.appearance.items.iter().all(|i| !i.visible());
                if plain && self.hidden(c)? {
                    changed = true;
                    continue;
                }
                return Err(self.no_images());
            }
            if resolves(c) {
                let copier = self.copier;
                self.copier = copier.or(copies_art(c).then_some(c.id));
                let listed = self.inside(c, |r| r.content(c, depth));
                self.copier = copier;
                let kids = listed?;
                let mut shown = with_effects(wrap(c, kids), c);
                if c.projection().is_some() && !makes_solid(c) {
                    // Its art is on its plane, with its geometry effects applied.
                    shown.appearance.effects.retain(|e| !is_geometry(&e.id));
                }
                out.push(Arc::new(shown));
                changed = true;
                continue;
            }
            if shows_graphics(c) {
                let shown = self.type_member(c, depth)?;
                changed |= !Arc::ptr_eq(&shown, c);
                out.push(shown);
                continue;
            }
            if is_graphic(c) {
                out.extend(self.graphic(c, depth)?);
                changed = true;
                continue;
            }
            if is_container(c) {
                // At the depth limit a group is kept, and not walked further, only when it holds no
                // group with members and nothing in it needs resolving.
                if depth >= MAX_DEPTH {
                    if nested_past(c, 1) || needs(c) {
                        return Err(self.too_deep());
                    }
                    out.push(c.clone());
                    continue;
                }
                let (kids, inner) = self.inside(c, |r| r.list(c.editing_children(), depth + 1))?;
                if inner {
                    out.push(Arc::new(with_effects(wrap(c, kids), c)));
                    changed = true;
                } else {
                    out.push(c.clone());
                }
                continue;
            }
            self.leaves += 1;
            if self.leaves > MAX_MEMBERS {
                return Err(self.too_many());
            }
            out.push(c.clone());
        }
        Ok((out, changed))
    }

    fn too_complex(&self) -> String {
        format!("{}: the clipping path is too complex to cut the art with", self.label)
    }

    fn uncombined(&self) -> String {
        format!("{} can't build solids from this art: the members of a compound shape are too complex to combine", self.label)
    }

    fn too_many(&self) -> String {
        format!("{} takes at most {MAX_MEMBERS} objects", self.label)
    }

    fn too_deep(&self) -> String {
        format!("{} can't build solids from art nested more than {MAX_DEPTH} levels deep", self.label)
    }

    /// `n`, plain art inside a clipping group, cut to `clip`: each shape's fills as its area inside
    /// the clip and each stroke as the part of its outline inside it, filled in the stroke's paint,
    /// after the geometry effects of the shape and of the groups it is in; hidden objects and guides
    /// left out. `None` when nothing of it is inside. Objects that build no solid stay as they are.
    fn clipped(&mut self, n: &Node, clip: &(PathData, FillRule), depth: usize) -> Result<Option<Node>, String> {
        if depth > MAX_DEPTH {
            return Err(self.too_deep());
        }
        self.spend(1)?;
        if is_container(n) {
            let mut kids = vec![];
            if n.appearance.effects.iter().any(|e| e.visible && is_geometry(&e.id)) || carried::plane_of(n).is_some() {
                // The group's geometry effects reshape its members together before the clip cuts
                // them, as they are drawn: each member becomes its reshaped outline. Type with inline
                // graphics in perspective then goes on its plane with them.
                if nested_past(n, MAX_DEPTH.saturating_sub(depth)) {
                    return Err(self.too_deep());
                }
                let mut shapes = members_apart(n, self.label, self.room)?;
                carried::reshape(&n.appearance.effects, &mut shapes, &GeomContext::of(n), self.room);
                carried::pin_frames(&mut shapes);
                carried::onto_plane(n, &mut shapes);
                // Copies cut as shapes of their own count beside the objects counted already.
                self.count_apart(shapes.iter().filter(|s| s.is_copy).count())?;
                let mut cut = vec![];
                for mut s in shapes {
                    let one_color = if self.place { s.in_one_color() } else { Adrift::default() };
                    if let Some(b) = s.gradient_box().filter(|_| self.place) {
                        mesh_paint::before_cut(&mut s.items, b);
                    }
                    let fit = s.spread_box().filter(|_| self.place);
                    let whole = one_color.on(mesh_paint::cut_from(shape(n, s.path, s.rule, s.items), fit, s.whole));
                    if let Some(c) = self.clipped(&whole, clip, depth + 1)? {
                        cut.push((s.scopes, c));
                    }
                }
                kids = nest(n, cut, 0);
            } else {
                for c in n.editing_children() {
                    if !c.visible || c.is_guide() {
                        continue;
                    }
                    if let Some(c) = self.clipped(c, clip, depth + 1)? {
                        kids.push(Arc::new(c));
                    }
                }
            }
            return Ok((!kids.is_empty()).then(|| wrap(n, kids)));
        }
        let Some((path, rule)) = profile(n) else { return Ok(Some(n.clone())) };
        let items = solid_paints(n);
        // The fills' piece goes where the top fill is, the one Extrude & Bevel and Inflate build
        // their solid from, so the strokes above and below it keep their places. Rotate turns
        // every fill, so each fill is a piece in its own place.
        let top_fill = items.iter().rposition(|i| matches!(i, AppearanceItem::Fill(_)));
        let fill_pieces =
            if self.every_fill { items.iter().filter(|i| matches!(i, AppearanceItem::Fill(_))).count() } else { usize::from(top_fill.is_some()) };
        // Each cut makes a piece, counted before it is made: the shape was counted once already.
        let made = fill_pieces + items.iter().filter(|i| matches!(i, AppearanceItem::Stroke(_))).count();
        self.spend(made)?;
        self.leaves = self.leaves.saturating_add(made.saturating_sub(1));
        if self.leaves > MAX_MEMBERS {
            return Err(self.too_many());
        }
        let mut shapes = vec![carried::profile_of(n, path, rule, items)];
        carried::reshape(&n.appearance.effects, &mut shapes, &GeomContext::of(n), self.room);
        carried::pin_frames(&mut shapes);
        carried::onto_plane(n, &mut shapes);
        let more = made.saturating_mul(shapes.len().saturating_sub(1));
        self.count_apart(more)?;
        self.spend(more)?;
        let cut = |area: &PathData, rule: FillRule| -> Result<Option<PathData>, String> {
            self.spend_cut(area, &clip.0)?;
            let inside =
                po::try_boolean(area, rule, &clip.0, clip.1, po::BoolOp::Intersect, po::DEFAULT_PRECISION).map_err(|_| self.too_complex())?;
            Ok(inside.bounds().is_some().then_some(inside))
        };
        let mut pieces = vec![];
        for mut art in shapes {
            let one_color = if self.place { art.in_one_color() } else { Adrift::default() };
            if let Some(b) = art.gradient_box().filter(|_| self.place) {
                mesh_paint::before_cut(&mut art.items, b);
            }
            let fit = art.spread_box().filter(|_| self.place);
            let (path, rule, items) = (&art.path, art.rule, &art.items);
            // The cut leaves an area to fill without the outline that a contour gradient, or one
            // along or across a stroke, follows.
            let whole = |item: &AppearanceItem| if self.place { mesh_paint::traced(item, &art) } else { None };
            let fills: Vec<AppearanceItem> = items.iter().filter(|i| matches!(i, AppearanceItem::Fill(_))).cloned().collect();
            // Every fill paints the same area: it is cut once.
            let mut fill_area: Option<Option<PathData>> = None;
            for (k, item) in items.iter().enumerate() {
                match item {
                    AppearanceItem::Fill(_) if self.every_fill || Some(k) == top_fill => {
                        let area = match &fill_area {
                            Some(area) => area.clone(),
                            None => fill_area.insert(cut(path, rule)?).clone(),
                        };
                        if let Some(area) = area {
                            let painted = if self.every_fill { vec![item.clone()] } else { fills.clone() };
                            let piece = shape(n, area, FillRule::NonZero, painted);
                            pieces.push(Arc::new(one_color.on(mesh_paint::cut_from(piece, fit, whole(item)))));
                        }
                    }
                    AppearanceItem::Fill(_) => {}
                    AppearanceItem::Stroke(s) => {
                        let (outline, outline_rule) = region(path, rule, item);
                        if let Some(area) = cut(&outline, outline_rule)? {
                            let mut fill = FillLayer::new(s.paint.stroke_as_fill());
                            fill.opacity = s.opacity;
                            (fill.blend, fill.darkened) = (s.blend, s.darkened);
                            let piece = shape(n, area, FillRule::NonZero, vec![AppearanceItem::Fill(fill)]);
                            pieces.push(Arc::new(one_color.on(mesh_paint::cut_from(piece, fit.map(|b| s.paint_bounds(b)), whole(item)))));
                        }
                    }
                }
            }
        }
        Ok((!pieces.is_empty()).then(|| wrap(n, pieces)))
    }
}

/// The letters of type `n` with its fills, strokes and type path, and without its inline graphics, which
/// keep their room in the lines. `resolved` is the text of `n` with the current sizes of its graphics, when
/// `n` holds other ones. The group of the letters and the graphics has the transparency and the
/// effects of `n`. The letters keep the Pathfinder effects that combine them, and a 3D effect, which tells that
/// the solid is that of the flat type ([`carried::plane_of`]).
fn letters_alone(n: &Node, resolved: Option<TextObject>) -> Node {
    let combined = n.combines_letters();
    let mut letters = n.clone();
    if let Some(t) = resolved {
        letters.kind = NodeKind::Text(Box::new(t));
    }
    (letters.opacity, letters.blend) = (1.0, BlendMode::Normal);
    if let Some(extras) = letters.extras_if_any() {
        extras.mask = None;
        extras.exclude_effect_paint = false;
    }
    letters.appearance.effects.retain(|e| is_three_d(&e.id) || combined && is_pathfinder(&e.id));
    if let NodeKind::Text(t) = &mut letters.kind {
        t.runs.iter_mut().filter_map(|run| run.inline.as_mut()).for_each(|art| art.symbol.clear());
    }
    letters
}

/// Does each shape in `n`, plain art, have the outline that a solid is built from ([`super::members`])? Type
/// is outlined to answer.
fn all_build(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => n.editing_children().iter().filter(|c| c.visible && !c.is_guide()).all(|c| all_build(c)),
        NodeKind::Path { clipping, .. } => !clipping,
        NodeKind::Compound { .. } => true,
        _ => profile(n).is_some(),
    }
}

/// The anchors that placing `n` itself moves: its own ([`Node::own_anchors`]) and those of the areas
/// where it is drawn over other members of an Intertwine group ([`tier_areas`]).
fn placed_anchors(n: &Node) -> usize {
    tier_areas(n).fold(n.own_anchors(), |sum, (_, area)| sum.saturating_add(area.anchor_count()))
}

/// The anchors of every object in the symbol art `art` ([`placed_anchors`]), with those in the art of
/// the opacity masks that placing it moves ([`MaskScope::moves`]). An unlinked mask stays where it is,
/// and every instance shares its art.
fn anchors_to_place(art: &Node) -> usize {
    sum_within(art, MaskScope::default(), &mut |_| false, &placed_anchors)
}

/// Count the anchors that placing the symbol art of `n` moves among the steps left for all 3D geometry
/// before the art is placed, as [`Resolver::content`] counts those of an instance it lists. `false` when
/// they do not fit. An object other than a symbol instance counts nothing.
pub(crate) fn spend_symbol_anchors(doc: Option<&Document>, n: &Node) -> bool {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return true };
    spend_art_anchors(doc, symbol)
}

/// [`spend_symbol_anchors`] for the art of the symbol named `symbol`, placed once.
pub(crate) fn spend_art_anchors(doc: Option<&Document>, symbol: &str) -> bool {
    let art = doc.and_then(|d| d.symbols.iter().find(|s| s.name == symbol)).map(|s| &s.art);
    art.is_none_or(|art| spend_geometry_work(anchors_to_place(art).saturating_mul(ANCHOR_WORK)))
}

/// Count the anchors that the 9-slice guides of the symbol of `n` added in `placed`, its art as the
/// guides placed it, past those [`spend_symbol_anchors`] counted: a copy of an object that crosses the
/// guides in each cell it reaches, with the opacity masks that move with it. `false` when they do not
/// fit. A symbol without guides, or an object other than a symbol instance, counts nothing.
pub(crate) fn spend_sliced_anchors(doc: Option<&Document>, n: &Node, placed: &Node) -> bool {
    let (NodeKind::SymbolInstance { symbol, .. }, Some(doc)) = (&n.kind, doc) else { return true };
    if doc.symbol_nine_slice(symbol).is_none() {
        return true;
    }
    let Some(sym) = doc.symbols.iter().find(|s| s.name == *symbol) else { return true };
    let more = anchors_to_place(placed).saturating_sub(anchors_to_place(&sym.art));
    spend_geometry_work(more.saturating_mul(ANCHOR_WORK))
}

/// The steps of 3D geometry one object counts as when a Transform effect moves or copies it, as many
/// as a face.
const OBJECT_WORK: usize = 32;

/// The steps of 3D geometry ([`spend_geometry_work`]) that moving or copying `n` once with a Transform
/// effect counts as: its objects and their anchors, with those in the art of the opacity masks that
/// move with it, as [`anchors_to_place`] takes them.
pub(crate) fn placing_work(n: &Node) -> usize {
    let work = |c: &Node| placed_anchors(c).saturating_mul(ANCHOR_WORK).saturating_add(OBJECT_WORK);
    sum_within(n, MaskScope::default(), &mut |_| false, &work)
}

/// The anchors of every object in `made`, the copies that a live object made ([`placed_anchors`]), with
/// those in the art of their opacity masks. The copies of a repeat each hold the art of an unlinked
/// mask, which counts for each; art that copies share counts once.
fn anchors_of(made: &[Arc<Node>]) -> usize {
    let mut seen = HashSet::new();
    let mut first = |art: &Arc<Node>| seen.insert(Arc::as_ptr(art));
    made.iter().fold(0, |sum, n| sum.saturating_add(sum_within(n, MaskScope::default(), &mut first, &placed_anchors)))
}

/// What `each` gives for every object in `n`, which is in the scope `outer`, and in the art of its
/// opacity masks, together: the masks that move with it, and the others whose art `unlinked` takes.
fn sum_within(n: &Node, outer: MaskScope, unlinked: &mut dyn FnMut(&Arc<Node>) -> bool, each: &dyn Fn(&Node) -> usize) -> usize {
    let scope = outer.at(n);
    let mut sum = each(n);
    if let Some(m) = &n.extras().mask
        && (scope.moves(m) || unlinked(&m.art))
    {
        sum = sum.saturating_add(sum_within(&m.art, scope.mask_art(), unlinked, each));
    }
    for c in n.children().into_iter().flatten() {
        sum = sum.saturating_add(sum_within(c, scope, unlinked, each));
    }
    sum
}

/// The area clipping path `first` keeps, as the renderer clips by it ([`crate::clip_outline`]): a
/// nested clipping group's own clipping path, the union of a group's members. Empty when it keeps
/// nothing.
fn clip_area(first: &Node) -> (PathData, FillRule) {
    crate::clip_outline(first).map_or_else(|| (PathData::default(), FillRule::NonZero), |(bp, rule)| (PathData::from_bezpath(&bp), rule))
}

/// `pieces`, each with the [`Scope`]s of the groups it was in, back in groups of `n`'s id with
/// those groups' opacity, blending mode and opacity mask: consecutive pieces sharing the scope at
/// `level` go into one group, so its transparency applies to them together. `level` stays below the
/// nesting the pieces came from ([`nested_past`]).
fn nest(n: &Node, pieces: Vec<(Vec<Scope>, Node)>, level: usize) -> Vec<Arc<Node>> {
    let mut out = vec![];
    let mut run: Vec<(Vec<Scope>, Node)> = vec![];
    let mut key: Option<Scope> = None;
    let close = |run: &mut Vec<(Vec<Scope>, Node)>, scope: Option<Scope>, out: &mut Vec<Arc<Node>>| {
        let Some(scope) = scope else { return };
        out.push(Arc::new(scope.group(n.id, nest(n, std::mem::take(run), level + 1))));
    };
    for (scopes, piece) in pieces {
        let here = scopes.get(level).cloned();
        if here.as_ref().map(|s| s.key) != key.as_ref().map(|s| s.key) {
            close(&mut run, key.take(), &mut out);
            key = here.clone();
        }
        match here {
            Some(_) => run.push((scopes, piece)),
            None => out.push(Arc::new(piece)),
        }
    }
    close(&mut run, key, &mut out);
    out
}

/// Does `n` carry a visible effect?
fn has_effects(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible)
}

/// Does the group `n` hold shown objects nested more than `levels` deep in groups and layers?
/// Only the members [`super::members`] walks are followed: hidden members and the original shapes of a
/// Shaper group are skipped, and the paths of a compound path are one shape. Walked without
/// recursion.
fn nested_past(n: &Node, levels: usize) -> bool {
    let mut stack = vec![(n, 0usize)];
    while let Some((n, level)) = stack.pop() {
        if level > levels {
            return true;
        }
        if level == 0 || is_container(n) {
            stack.extend(n.editing_children().iter().filter(|c| c.visible).map(|c| (&**c, level + 1)));
        }
    }
    false
}

/// Does the clipping path `n` reach objects nested more than `levels` deep along the members that
/// [`Node::clip_shapes`] visits: the clipping path of a clipping group, the shown members of other
/// groups and layers (not a group's shaper), and every member of a live object. Walked without
/// recursion.
fn clip_nested_past(n: &Node, levels: usize) -> bool {
    let mut stack = vec![(n, 0usize)];
    while let Some((n, level)) = stack.pop() {
        if level > levels {
            return true;
        }
        match &n.kind {
            NodeKind::Group { children, clip: true } => {
                stack.extend(vectorcraft_doc::clipping_path_in(children).and_then(|k| children.get(k)).map(|c| (&**c, level + 1)))
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                let skip = usize::from(n.extras().shaper.is_some());
                stack.extend(children.iter().skip(skip).filter(|c| c.visible).map(|c| (&**c, level + 1)));
            }
            NodeKind::Compound { .. } | NodeKind::SymbolInstance { .. } => {}
            _ => stack.extend(kids(n).iter().map(|c| (&**c, level + 1))),
        }
    }
    false
}

fn missing_symbol(label: &str, symbol: &str) -> String {
    format!("{label} can't build a solid from the instance of symbol \"{symbol}\": the symbol's art isn't available")
}

/// The refusal of a placed document whose file, named `file`, isn't read.
fn unread(label: &str, file: &str) -> String {
    format!(
        "{label} can't build a solid from the placed document \"{file}\": its file isn't read. Relink or update it in the Links panel, or place fewer files inside one another."
    )
}

/// The name of a file that isn't read, or is shown by its saved preview, of a placed document that `n`
/// shows, also in the art of its symbol instances and of its other placed documents. `seen` holds the
/// names of the symbols and the keys of the files looked into already.
fn unread_file(doc: Option<&Document>, n: &Node, seen: &mut HashSet<String>, depth: usize) -> Option<String> {
    if !n.visible || n.is_guide() || depth > MAX_DEPTH {
        return None;
    }
    let art = match &n.kind {
        NodeKind::PlacedDocument(p) if p.is_unread(doc) => return Some(p.link.name().to_string()),
        NodeKind::PlacedDocument(p) if !vectorcraft_doc::placed_document::crossed() && seen.insert(format!("file {}", p.key)) => {
            p.art_read(doc).0.map(|read| read.shown_art().clone())
        }
        NodeKind::SymbolInstance { symbol, .. } if seen.insert(format!("symbol {symbol}")) => {
            doc.and_then(|d| d.symbols.iter().find(|s| s.name == *symbol)).map(|s| s.art.clone())
        }
        _ => None,
    };
    // An instance shows the root of its symbol's art also when that is hidden.
    let members = art.as_deref().map_or_else(|| kids(n), kids);
    let own = art.as_deref().filter(|art| kids(art).is_empty());
    own.into_iter().chain(members.iter().map(|c| &**c)).find_map(|c| unread_file(doc, c, seen, depth + 1))
}

/// The symbol of a visible instance among the members of `n`, at any depth, that `doc` does not hold.
fn symbol_without_art<'a>(doc: Option<&Document>, n: &'a Node) -> Option<&'a str> {
    let mut stack = vec![n];
    while let Some(n) = stack.pop() {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && !doc.is_some_and(|d| d.symbols.iter().any(|s| s.name == *symbol))
        {
            return Some(symbol);
        }
        stack.extend(kids(n).iter().filter(|c| c.visible).map(|c| &**c));
    }
    None
}

/// The members of `n`, none for an object without members. The original shapes a Shaper group keeps
/// as its first member are left out: they are not drawn, so they make no solid.
fn kids(n: &Node) -> &[Arc<Node>] {
    let sources = usize::from(n.extras().shaper.is_some() && !n.clips());
    n.children().and_then(|ch| ch.get(sources..)).unwrap_or_default()
}

/// A path of `n`'s id on `path`, painted by `items` under `rule`.
fn shape(n: &Node, path: PathData, rule: FillRule, items: Vec<AppearanceItem>) -> Node {
    let mut piece = Node::path(n.id, path, Appearance { items, ..Default::default() });
    if let NodeKind::Path { rule: r, .. } = &mut piece.kind {
        *r = rule;
    }
    piece
}

/// A plain group of `children` with `n`'s id, name, transparency and sampling exclusion.
fn wrap(n: &Node, children: Vec<Arc<Node>>) -> Node {
    let mut g = Node::group(n.id, children);
    g.name = n.name.clone();
    g.opacity = n.opacity;
    g.blend = n.blend;
    if n.extras().exclude_effect_paint {
        g.extras_mut().exclude_effect_paint = true;
    }
    if let Some(mask) = &n.extras().mask {
        g.extras_mut().mask = Some(mask.clone());
    }
    g
}

/// `g`, the group `n` was resolved into, with `n`'s appearance: a 3D effect's group reshapes its
/// members with its geometry effects ([`super::members`]), which read its stroke as they do when `n` is
/// drawn. A group's own fills and strokes build no solid.
fn with_effects(mut g: Node, n: &Node) -> Node {
    g.appearance = n.appearance.clone();
    g
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Affine, Point, shapes};
    use vectorcraft_doc::{CharStyle, InlineArt, Symbol, TextRun, color::Color};

    #[test]
    fn rejected_inline_placements_keep_earlier_measurements() {
        let mut doc = Document::new(100.0, 100.0);
        let square = Arc::new(Node::path(
            NodeId(1),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        ));
        let group = Node::group(NodeId(2), vec![square.clone(), square]);
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "B".into(), xf: Affine::IDENTITY });
        for (name, art) in [("A", instance), ("B", group)] {
            doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let text = |name| {
            let style = CharStyle::default();
            let mut t = TextObject::point(Point::new(20.0, 40.0), "H", style.clone());
            t.runs.push(TextRun::inline(InlineArt::new(name), style));
            t
        };
        let (a, b) = (text("A"), text("B"));
        let node = |t: &TextObject| Node::new(NodeId(4), NodeKind::Text(Box::new(t.clone())));
        let mut r = Resolver {
            host: Some(&doc),
            unmounted: false,
            mounted: None,
            label: "Extrude",
            every_fill: false,
            place: false,
            room: Room::of(&node(&a), super::super::EXTRUDE),
            leaves: 0,
            work: 0,
            nodes: Default::default(),
            cuts: 0,
            apart: false,
            shown: None,
            file: None,
            inlines: 0,
            measured: Default::default(),
            runs: Default::default(),
            graphic: None,
            copier: None,
            wasted: 0,
            left_out: None,
            graphics_out: vec![],
            sought: None,
            sought_out: None,
        };
        let places = |r: &mut Resolver<'_>, t| r.type_parts(&node(t), t).unwrap().iter().any(|n| is_graphic(n));
        assert!(places(&mut r, &a));
        let charged = r.measured.clone();
        // There is room to place the instance once its bounds are known, but measuring
        // them again needs to read B's art, and placing B itself cannot fit either.
        r.work = MAX_WORK - 1;
        assert!(doc.inline_bounds().measure_within(&a, 1).is_none());
        assert!(!places(&mut r, &b));
        assert_eq!(r.measured, charged);
        assert!(places(&mut r, &a));
    }
}
